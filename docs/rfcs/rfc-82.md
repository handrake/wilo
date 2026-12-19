# RFC-82: Pure MVCC Snapshots, Optimistic Concurrency Control, and SSI Transactions (`std/mvcc_tx.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-61 (`docs/rfcs/rfc-61.md`), RFC-65 (`docs/rfcs/rfc-65.md`), RFC-76 (`docs/rfcs/rfc-76.md`), RFC-81 (`docs/rfcs/rfc-81.md`)
- **Target:** Pure-Wilo O(1) MVCC snapshots, Optimistic Concurrency Control (OCC), and Serializable Snapshot Isolation (SSI) transactions in `std/mvcc_tx.wilo` (zero compiler changes)

---

## 1. Summary

In a conventional mutable database, snapshots require read-locks or version-chain garbage-collection epochs, and transactions require undo logs, lock tables, and deadlock detectors. Wilo's purely immutable architecture turns this upside down: every `MemTable` (RFC-65), `BTreeMap` (RFC-61), and `Version` (RFC-76) is **already a persistent immutable value**.

RFC-82 introduces **`std/mvcc_tx.wilo`**, providing:
1. **`O(1)` Zero-Copy MVCC Snapshots (`Snapshot`):** Capturing a consistent read-only view of the entire database costs a constant-time struct allocation and a single snapshot pin in `LsmState` (RFC-81) to protect referenced SSTables from GC.
2. **Pure Optimistic Concurrency Control (`SnapshotIsolation`)** and **Serializable Snapshot Isolation (`Serializable` / SSI):** Transactions execute purely against a `Snapshot` overlaid with a local persistent `(BTreeMap bytes TxWrite)` write buffer, tracking point and range read predicates. At `tx-commit`, a pure validator checks write-write conflicts (OCC) and `rw`-antidependency dangerous structures (SSI) against a bounded `commit_history`, committing atomically as a single RFC-65 `WriteBatch` or returning `(Err (TxConflictErr ...))` with **zero rollback I/O**.

### Goals
- **`O(1)` snapshot creation and abort:** Creating a `Snapshot` copies zero data; aborting a `Tx` simply drops its pure local write buffer and unpins its snapshot—zero undo logs, zero WAL rollback records.
- **Read-Your-Own-Writes:** Inside a transaction, `tx-get` and `tx-scan` merge the local persistent `(BTreeMap bytes TxWrite)` over the underlying `Snapshot` seamlessly.
- **Two isolation levels:**
  - **`SnapshotIsolation` (OCC):** Prevents dirty reads, non-repeatable reads, and lost updates (first-committer-wins write-write conflict detection).
  - **`Serializable` (SSI):** Additionally prevents write skew and phantom reads by tracking point-read and range-read predicates and rejecting dangerous `T1 -rw-> T2 -rw-> T3` cycles (Cahill/Fekete SSI protocol).
- **Composable pure API:** Supports both manual transaction threading and savepoints (`tx-savepoint` is literally binding an earlier immutable `Tx` value!).

### Non-Goals
- Pessimistic two-phase locking (2PL) or distributed two-phase commit (2PC).
- Unbounded transaction sizes exceeding available WasmGC heap memory (write sets live in persistent `BTreeMap` until commit).

---

## 2. Motivation for Functional MVCC & SSI

Pure functional immutability yields three major simplifications over imperative transaction managers:

1. **Free Savepoints:** Because `(Tx)` is purely immutable, saving a checkpoint inside a complex transaction requires **zero extra code**—keep `tx0`, continue with `tx1`, and rolling back to the savepoint is simply continuing with `tx0`!
2. **Deterministic Conflict Validation:** Because `commit_history` is an explicit immutable `(Vec CommittedTxRecord)` inside `(TxManager s)`, conflict detection is a pure function `tx-validate` that can be unit-tested exhaustively and formally verified for serializability.
3. **Zero Write Amplification on Abort:** Conflicted transactions never touch the WAL or MemTable; retrying a conflicted transaction simply calls `tx-begin` on the latest `TxManager` state.

---

## 3. Data Representation & Protocol Architecture

### 3.1 Snapshot, Transaction & Conflict Types

```clojure
(deftype IsolationLevel
  (SnapshotIsolation)   ;; OCC: first-committer-wins (write-write conflict detection)
  (Serializable))       ;; SSI: OCC + rw-antidependency & range-phantom detection

(defrecord Snapshot
  [^i64 snapshot_id
   ^i64 seqno
   ^MemTable active_mem
   ^(Vec FrozenMem) immutables
   ^Version version])

(deftype TxWrite
  (TxPut bytes)
  (TxDelete)
  (TxMerge bytes))

(defrecord ReadRange
  [^(Option bytes) lo   ;; inclusive lower bound (None = unbounded)
   ^(Option bytes) hi]) ;; inclusive upper bound (None = unbounded)

(defrecord Tx
  [^i64 tx_id
   ^IsolationLevel isolation
   ^Snapshot snapshot
   ^(BTreeMap bytes TxWrite) writes
   ^(OrdSet bytes) point_reads
   ^(Vec ReadRange) range_reads
   ^bool read_only])

(defrecord CommittedTxRecord
  [^i64 tx_id
   ^i64 start_seqno
   ^i64 commit_seqno
   ^(OrdSet bytes) write_keys
   ^(OrdSet bytes) read_keys
   ^(Vec ReadRange) read_ranges
   ^bool has_in_rw      ;; another concurrent tx had rw-antidependency into this tx
   ^bool has_out_rw])   ;; this tx had rw-antidependency into another concurrent tx

(deftype TxConflict
  (WriteWriteConflict bytes i64)    ;; key, conflicting commit_seqno
  (SerializationFailure bytes i64)  ;; key causing SSI dangerous structure, commit_seqno
  (HistoryTruncated i64))           ;; tx start_seqno older than retained commit_history

(deftype TxError
  (TxConflictErr TxConflict)
  (TxDbErr DbError)
  (TxReadOnly))

(defrecord TxManager [s]
  [^(LsmState s) lsm
   ^i64 next_tx_id
   ^(Vec CommittedTxRecord) commit_history
   ^i64 max_history_len
   ^i64 oldest_tracked_seqno])
```

### 3.2 Read Overlay Semantics (`tx-get` & `tx-scan`)

- **`tx-get`:**
  1. Look up `key` in `tx.writes` (`BTreeMap` `O(log w)`).
     - `(Some (TxPut v))` → return `(Some v)` (no snapshot read needed; still record `key` if needed for SSI).
     - `(Some (TxDelete))` → return `(None)`.
     - `(Some (TxMerge operand))` → resolve base from `snapshot` and fold with `operand`.
     - `(None)` → probe `lsm-get-at` using `tx.snapshot.seqno`.
  2. When `tx.isolation == Serializable`, record `key` in `tx.point_reads`.
- **`tx-scan`:**
  1. Merge the persistent `BTreeMap` range `[lo, hi]` with `lsm-scan-open` at `tx.snapshot.seqno` (local `tx.writes` shadow snapshot entries for equal keys; `TxDelete` suppresses snapshot keys).
  2. When `tx.isolation == Serializable`, append `(ReadRange lo hi)` to `tx.range_reads`.

### 3.3 Pure OCC & SSI Validation at `tx-commit`

Let `T` be the committing transaction with `start = T.snapshot.seqno` and write set `W(T) = keys(T.writes)`.
If `T.writes` is empty (read-only commit), unpin `T.snapshot` and return `(Ok (tuple start mgr1))` in `O(1)` time (for `SnapshotIsolation`; for `Serializable`, verify read-only safety against concurrent writers if not a safe read-only snapshot).

Otherwise, `tx-validate` inspects every `C` in `commit_history` with **`C.commit_seqno > T.snapshot.seqno`** (transactions committed concurrently after `T` started):

1. **History coverage check:** If `T.snapshot.seqno < mgr.oldest_tracked_seqno`, return `(Err (HistoryTruncated oldest_tracked_seqno))` conservatively (never falsely commits an unsafe transaction!).
2. **Write-Write conflict check (OCC & SSI):** If `W(T) ∩ C.write_keys != ∅` for any concurrent `C`, return `(Err (WriteWriteConflict conflict_key C.commit_seqno))`.
3. **SSI `rw`-antidependency check (`Serializable` only):**
   - `T` has an **outgoing** `rw`-edge to `C` (`T -rw-> C`) if `C.write_keys` intersects `T.point_reads` or falls inside any `(ReadRange lo hi)` in `T.range_reads`.
   - `C` has an **outgoing** `rw`-edge to `T` (`C -rw-> T`, i.e., an **incoming** `rw`-edge into `T`) if `W(T)` intersects `C.read_keys` or falls inside any `ReadRange` in `C.read_ranges`.
   - **Dangerous structure rejection (Cahill's Theorem):** Reject with `(Err (SerializationFailure key C.commit_seqno))` if:
     - `T` has **both** an incoming `rw`-edge and an outgoing `rw`-edge (`C1 -rw-> T -rw-> C2`), **OR**
     - `C -rw-> T` and `C.has_in_rw` is `true` (`X -rw-> C -rw-> T`), **OR**
     - `T -rw-> C` and `C.has_out_rw` is `true` (`T -rw-> C -rw-> Y`).
4. **Atomic commit:** Build a single RFC-65 `WriteBatch` from `T.writes`, call `lsm-write-batch` to obtain `commit_seqno`, update `has_in_rw`/`has_out_rw` flags on affected `CommittedTxRecord`s, append `T`'s `CommittedTxRecord`, prune history records older than `min(all active snapshot seqnos)` (bounded by `max_history_len`), and unpin `T.snapshot`.

---

## 4. Public API & Type Signatures

Module: `std/mvcc_tx.wilo` (internal helpers use `tx--*` / `snapshot--*`; all records destructured via `match`).

| Function | Polymorphic Type | Semantics |
| :--- | :--- | :--- |
| `snapshot-create` | `forall s. (fn [(LsmState s)] (tuple Snapshot (LsmState s)))` | `O(1)` pure zero-copy MVCC snapshot + GC pin |
| `snapshot-release` | `forall s. (fn [(LsmState s) Snapshot] (LsmState s))` | `O(1)` pure snapshot unpin |
| `snapshot-get` | `forall s. (fn [(LsmState s) Snapshot bytes] (Result (tuple (Option bytes) (LsmState s)) DbError))` | Point read strictly at `snapshot.seqno` |
| `tx-manager-new` | `forall s. (fn [(LsmState s) i64] (TxManager s))` | Wraps `LsmState` with bounded `max_history_len` (e.g. `4096`) |
| `tx-begin` | `forall s. (fn [(TxManager s) IsolationLevel] (tuple Tx (TxManager s)))` | Starts read-write transaction with pinned `Snapshot` |
| `tx-begin-read-only` | `forall s. (fn [(TxManager s)] (tuple Tx (TxManager s)))` | Starts lightweight read-only transaction |
| `tx-get` | `forall s. (fn [(TxManager s) Tx bytes] (Result (tuple (Option bytes) Tx (TxManager s)) TxError))` | Read-your-writes lookup; tracks point read for SSI |
| `tx-scan` | `forall s. (fn [(TxManager s) Tx (Option bytes) (Option bytes)] (Result (tuple (Vec (tuple bytes bytes)) Tx (TxManager s)) TxError))` | Merged range scan over local writes + snapshot; records `ReadRange` for SSI |
| `tx-put` | `(fn [Tx bytes bytes] (Result Tx TxError))` | Pure local write buffer insert (`Err TxReadOnly` if read-only) |
| `tx-delete` | `(fn [Tx bytes] (Result Tx TxError))` | Pure local tombstone insert |
| `tx-merge` | `(fn [Tx bytes bytes] (Result Tx TxError))` | Pure local associative merge operand insert |
| `tx-validate` | `(fn [(Vec CommittedTxRecord) i64 Tx] (Result (Vec CommittedTxRecord) TxConflict))` | `^pure` OCC/SSI conflict checker returning updated history flags or conflict |
| `tx-commit` | `forall s. (fn [(TxManager s) Tx] (Result (tuple i64 (TxManager s)) TxError))` | Validates, commits single `WriteBatch`, updates history, unpins snapshot |
| `tx-abort` | `forall s. (fn [(TxManager s) Tx] (TxManager s))` | `O(1)` abort: drops local writes and unpins snapshot |

---

## 5. Correctness, Complexity & Pure-Functional Invariants

1. **Snapshot isolation guarantee:** Every read inside `Tx` observes the exact database state at `tx.snapshot.seqno` plus `Tx`'s own prior writes, completely isolated from concurrent commits and compactions.
2. **Serializability soundness (SSI):** Every serialization cycle in a snapshot-isolated history contains at least two adjacent `rw`-antidependency edges (`T1 -rw-> T2 -rw-> T3`, Fekete et al. 2005). Because `tx-validate` rejects any commit completing a consecutive `rw`-edge pair (and conservatively rejects when `commit_history` has been truncated past `start_seqno`), every accepted `Serializable` history is guaranteed **strictly equivalent to a serial execution order** (no false positives are unsafe—only occasional safe false aborts).
3. **Atomicity (All-or-Nothing):** `tx-commit` emits a single RFC-65 `WriteBatch` written in one WAL record, so crashes can never expose partial transaction effects.
4. **Complexity:** `snapshot-create`, `tx-begin`, `tx-abort`, and savepoint restoration are `O(1)`. Local `tx-put`/`tx-delete` are `O(log |W|)`. Validation against `H` concurrent commits with write set size `|W|` and range predicates `|R|` is `O(H * (|W| log |W| + |R| * |W_c|))`.

---

## 6. Example Usage

```clojure
;; Serializable bank transfer demonstrating write-skew prevention and pure savepoints
(defn transfer-serializable [mgr from-acct to-acct amount]
  (let [p0 (tx-begin mgr (Serializable))
        tx0 (get p0 0)
        mgr1 (get p0 1)]
    (result-and-then
      (fn [r1]
        (match r1
          [(tuple opt-from tx1 mgr2)
           (let [bal-from (decode-i64-or opt-from 0)]
             (if (< bal-from amount)
               (Ok (tuple false (tx-abort mgr2 tx1)))
               (result-and-then
                 (fn [r2]
                   (match r2
                     [(tuple opt-to tx2 mgr3)
                      (let [bal-to (decode-i64-or opt-to 0)]
                        (result-and-then
                          (fn [tx3]
                            (result-and-then
                              (fn [tx4]
                                (result-map
                                  (fn [c] (tuple true (get c 1)))
                                  (tx-commit mgr3 tx4)))
                              (tx-put tx3 to-acct (encode-i64 (+ bal-to amount)))))
                          (tx-put tx2 from-acct (encode-i64 (- bal-from amount)))))]))
                 (tx-get mgr2 tx1 to-acct))))]))
      (tx-get mgr1 tx0 from-acct))))
```

---

## 7. Testing & Verification Plan

1. **Snapshot isolation & compaction survival:** Take `snap1`, perform 500 overwrites/deletes + flush + full bottommost compaction, assert `snapshot-get` on `snap1` returns every original value untouched, then release `snap1` and verify GC reclaims old SSTables.
2. **OCC Write-Write conflict tests:** Start `txA` and `txB` on the same `seqno`, have both modify key `"k"`, commit `txA` (succeeds), commit `txB` (must return `(Err (TxConflictErr (WriteWriteConflict "k" _)))`).
3. **Classic SSI Write-Skew anomaly test (Doctors on Call):** Initialize `"alice" = 1`, `"bob" = 1`. Start `txA` and `txB` under `Serializable`: `txA` reads both and sets `"alice" = 0`; `txB` reads both and sets `"bob" = 0`. Commit `txA` (succeeds), commit `txB` (must fail with `SerializationFailure`). Repeat under `SnapshotIsolation` and verify both commit (confirming the exact semantic boundary between SI and SSI).
4. **SSI Range-Phantom test:** `txA` scans `["dept:a", "dept:z"]` and inserts a summary key; concurrent `txB` inserts `"dept:m"` and reads summary; assert `tx-commit` rejects the phantom cycle.
5. **Pure Savepoint & History Truncation tests:** Verify reverting to an earlier immutable `Tx` value discards subsequent writes/reads; verify `max_history_len = 2` conservatively returns `HistoryTruncated` rather than allowing an unchecked commit.
