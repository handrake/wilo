# RFC-83: Functional Key-Value Store Facade (`std/kv.wilo`), Column Families, Merge Operators, and Formal Verification Contracts

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-12 (`docs/rfcs/rfc-12.md`), RFC-14 (`docs/rfcs/rfc-14.md`), RFC-17 (`docs/rfcs/rfc-17.md`), RFC-36 (`docs/rfcs/rfc-36.md`), RFC-37 (`docs/rfcs/rfc-37.md`), RFC-40 (`docs/rfcs/rfc-40.md`), RFC-55 (`docs/rfcs/rfc-55.md`), RFC-77 (`docs/rfcs/rfc-77.md`), RFC-81 (`docs/rfcs/rfc-81.md`), RFC-82 (`docs/rfcs/rfc-82.md`)
- **Target:** Ergonomic pure-Wilo KV store facade (`std/kv.wilo`) with Column Families, pure associative Merge Operators, transactional secondary indexes, and end-to-end formal verification contracts (zero compiler changes)

---

## 1. Summary

RFC-83 crowns the five-phase Functional Storage & LSM stack with **`std/kv.wilo`**: a clean, ergonomic, purely functional Key-Value Store facade suitable for real-world WasmGC applications—and simultaneously the **formal verification crown jewel** tying Wilo's Storage Stack (RFC-54..RFC-82) directly into Wilo's Formal Verification Stack (RFC-12..RFC-47).

`std/kv.wilo` delivers four high-level capabilities atop RFC-81 (`LsmState`) and RFC-82 (`TxManager`):
1. **Ergonomic KV Facade:** Uniform pure API (`kv-open`, `kv-get`, `kv-put`, `kv-delete`, `kv-delete-range`, `kv-merge`, `kv-batch`, `kv-scan`, `kv-snapshot`, `kv-tx-begin`/`kv-tx-commit`, `kv-flush`, `kv-compact`, `kv-close`).
2. **Column Families (`CfState`):** Logical keyspace namespaces stored in an immutable `(HashMap str CfState)` sharing a **single atomic WAL** so cross-CF writes and transactions commit atomically in one `WriteBatch`.
3. **Pure Associative Merge Operators (`MergeOp`):** Read-modify-write without prior disk reads (counters, append-only logs, LWW/G-Counter CRDTs), folded lazily on read and eagerly during compaction.
4. **Transactional Secondary Indexes & Formal Verification Contracts:** Automatic order-preserving secondary indexes via RFC-55 composite keys, paired with `defmodel` (RFC-37), `definv` (RFC-17), `requires`/`ensures` (RFC-14), `defequiv` (RFC-36), and `GhostFS`/`MemFS` crash-refinement specifications (RFC-40, RFC-77).

### Goals
- Provide a single, cohesive pure-functional KV API usable with either real WASI Preview 1 storage (RFC-9/RFC-72) or deterministic in-memory `MemFS` (RFC-77).
- Support atomic multi-CF `KvBatch` commits and cross-CF SSI transactions via a shared WAL and sequence-number space.
- Supply ready-to-use pure associative merge operators (`merge-op-i64-add`, `merge-op-bytes-append`, `merge-op-lww-register`) with verified associativity laws.
- Specify machine-checkable formal contracts proving logical map equivalence across flush/compaction and prefix-atomic durability across arbitrary crashes.

### Non-Goals
- Network RPC server, SQL query planner, or distributed consensus (Raft/Paxos)—those can be layered cleanly on top of `std/kv.wilo`.
- Non-associative or stateful/effectful merge operators (all `MergeOp` callbacks must be `^pure`).

---

## 2. Motivation for a Verified Functional KV Facade

Storage engines are notoriously subtle: compaction bugs silently resurrect deleted keys, column-family flushes can diverge from shared WALs, secondary indexes drift out of sync on partial failures, and crash recovery edge cases hide for years.

Because Wilo's entire LSM engine is **purely immutable**, its mathematical model is astonishingly clean:
- An entire multi-level LSM tree with MemTables, SSTables, Bloom filters, Range Tombstones, VLog `.blob` files, and Block Caches refines to a simple mathematical **`(Map bytes bytes)`** (RFC-37).
- **Flush and Compaction are pure no-ops in the abstract model** (`defequiv` in RFC-36): they reorganize physical storage while preserving the exact `(Map bytes bytes)` meaning for every active snapshot.
- **Secondary index maintenance** runs inside RFC-82's atomic `Tx` / `KvBatch`, making index-to-primary drift impossible.

---

## 3. Data Representation & Architecture

### 3.1 Column Families, Merge Operators & Secondary Indexes

```clojure
(defrecord MergeOp
  [^str name
   ^(fn [bytes (Option bytes) (Vec bytes)] (Option bytes)) full_merge
   ^(fn [bytes bytes bytes] (Option bytes)) partial_merge])

(defrecord CfConfig
  [^str name
   ^LsmConfig lsm_config
   ^(Option MergeOp) merge_op])

(defrecord IndexSpec
  [^str name
   ^str primary_cf
   ^str index_cf
   ^(fn [bytes bytes] (Option bytes)) extract_index_key]) ;; pure extractor

(defrecord CfState
  [^i32 cf_id
   ^str name
   ^MemTable active_mem
   ^(Vec FrozenMem) immutables
   ^VersionSet version_set
   ^(Option MergeOp) merge_op])

(deftype KvOp
  (KvPut str bytes bytes)
  (KvDelete str bytes)
  (KvDeleteRange str bytes bytes)
  (KvMerge str bytes bytes))

(defrecord KvBatch
  [^(Vec KvOp) ops])

(defrecord KvStore [s]
  [^(StorageBackend s) backend
   ^s fs_state
   ^(HashMap str CfState) cfs        ;; always contains "default" (cf_id = 0)
   ^i32 next_cf_id
   ^WalWriter shared_wal             ;; single WAL across all CFs for atomic batches
   ^i64 active_wal_id
   ^i64 next_seqno
   ^(Cache BlockKey BytesView) block_cache
   ^(Vec IndexSpec) indexes
   ^(TxManager s) tx_mgr
   ^bool closed])
```

### 3.2 Pure Associative Merge Operator Semantics

When `kv-merge` writes an operand `op_n` for key `k`, it appends a `ValueKind::Merge` entry directly to `active_mem` and the WAL—performing **zero reads**.
- **On read (`kv-get`):** Collects merge operands `[op_1, op_2, ..., op_m]` (oldest to newest) until hitting a base `Put(base)` or `Delete`/`None`, then invokes `(full_merge k base operands)`.
- **On compaction (RFC-79):** Adjacent merge operands in the same snapshot stripe are folded via `(partial_merge k older newer)`—or collapsed into a single `Put` when reaching a base value in the bottommost level.
- **Built-in operators:**
  - `merge-op-i64-add`: little-endian 8-byte signed counter addition.
  - `merge-op-bytes-append`: length-prefixed byte-list concatenation.
  - `merge-op-lww-register`: last-writer-wins `(timestamp_i64, payload)` CRDT merge.

### 3.3 Transactional Secondary Indexes

Each `IndexSpec` maps a primary record `(pk, val)` to an optional secondary key `sk = (extract_index_key pk val)`. Using RFC-55 order-preserving encoding:
- Index key stored in `index_cf`: `(encode-tuple (tuple sk pk))` → empty `bytes` (or projection).
- On `kv-put` / `kv-delete` / `tx-commit` affecting `primary_cf`: read the previous value of `pk` inside the same atomic transaction, delete the stale `(encode-tuple (tuple old_sk pk))` if present, and insert `(encode-tuple (tuple new_sk pk))` if `(Some new_sk)`—all committed in **one atomic `WriteBatch`**.
- `kv-index-scan` performs a prefix range scan on `index_cf` over `[encode-prefix(lo_sk), encode-prefix(hi_sk)]` and yields matching `(sk, pk)` pairs in strict secondary-key order.

---

## 4. Public API & Type Signatures

Module: `std/kv.wilo` (internal helpers use `kv--*`; all records destructured via `match`).

| Function | Polymorphic Type | Semantics |
| :--- | :--- | :--- |
| `kv-open` | `forall s. (fn [(StorageBackend s) s LsmConfig] (Result (KvStore s) DbError))` | Opens/recovers store with `"default"` CF |
| `kv-close` | `forall s. (fn [(KvStore s)] (Result (KvStore s) DbError))` | Syncs shared WAL and closes store |
| `kv-create-cf` | `forall s. (fn [(KvStore s) CfConfig] (Result (KvStore s) DbError))` | Creates a new named Column Family |
| `kv-drop-cf` | `forall s. (fn [(KvStore s) str] (Result (KvStore s) DbError))` | Drops a non-default CF and marks its SSTs for GC |
| `kv-get` | `forall s. (fn [(KvStore s) bytes] (Result (tuple (Option bytes) (KvStore s)) DbError))` | Gets key from `"default"` CF (resolving merge ops & VLog) |
| `kv-put` | `forall s. (fn [(KvStore s) bytes bytes] (Result (KvStore s) DbError))` | Puts `k -> v` in `"default"` CF (updating any secondary indexes) |
| `kv-delete` | `forall s. (fn [(KvStore s) bytes] (Result (KvStore s) DbError))` | Deletes `k` from `"default"` CF (cleaning secondary indexes) |
| `kv-delete-range` | `forall s. (fn [(KvStore s) bytes bytes] (Result (KvStore s) DbError))` | Deletes range `[start, end)` in `"default"` CF |
| `kv-merge` | `forall s. (fn [(KvStore s) str bytes bytes] (Result (KvStore s) DbError))` | Appends pure merge operand to CF `cf_name` |
| `kv-batch` | `forall s. (fn [(KvStore s) KvBatch] (Result (KvStore s) DbError))` | Atomically commits multi-CF batch via shared WAL |
| `kv-scan` | `forall s. (fn [(KvStore s) str (Option bytes) (Option bytes)] (Result (tuple (Vec (tuple bytes bytes)) (KvStore s)) DbError))` | Range scan over CF `cf_name` in `[lo, hi]` |
| `kv-snapshot` | `forall s. (fn [(KvStore s)] (tuple Snapshot (KvStore s)))` | `O(1)` consistent snapshot across all CFs |
| `kv-tx-begin` | `forall s. (fn [(KvStore s) IsolationLevel] (tuple Tx (KvStore s)))` | Begins OCC or SSI transaction |
| `kv-tx-commit` | `forall s. (fn [(KvStore s) Tx] (Result (tuple i64 (KvStore s)) TxError))` | Validates and atomically commits transaction + index updates |
| `kv-register-index` | `forall s. (fn [(KvStore s) IndexSpec] (Result (KvStore s) DbError))` | Registers secondary index and backfills existing primary rows |
| `kv-index-scan` | `forall s. (fn [(KvStore s) str (Option bytes) (Option bytes)] (Result (tuple (Vec (tuple bytes bytes)) (KvStore s)) DbError))` | Scans secondary index returning ordered `(index_key, primary_key)` pairs |
| `kv-flush` | `forall s. (fn [(KvStore s) str] (Result (KvStore s) DbError))` | Flushes immutable MemTables for CF `cf_name` |
| `kv-compact` | `forall s. (fn [(KvStore s) str] (Result (tuple (Option CompactionStats) (KvStore s)) DbError))` | Runs one planned compaction + snapshot-safe GC for CF `cf_name` |

---

## 5. Formal Verification Contracts (Bridging RFC-12..RFC-47)

`std/kv.wilo` attaches machine-checkable specifications consumed by `wilo verify` (RFC-12):

```clojure
;; 1. Abstract Mathematical Model (RFC-37 `defmodel`)
(defmodel LsmState (Map bytes bytes)
  (fn [db] (lsm--logical-map db (lsm-latest-seqno db))))

;; 2. Structural Data Invariants (RFC-17 `definv`)
(definv Version [v]
  (and
    ;; Every level >= 1 has strictly disjoint, sorted SSTable key ranges
    (forall [lvl (range 1 (vec-len (version-levels v)))]
      (sst-level-disjoint-sorted? (vec-get (version-levels v) lvl)))
    ;; Next file ID strictly exceeds every live SSTable and Blob ID
    (forall [fid (version-all-file-ids v)]
      (< fid (version-next-file-id v)))))

;; 3. Pure Associativity Law for MergeOp (RFC-14 `requires`/`ensures`)
(defcontract merge-op-associative [^MergeOp op ^bytes k ^bytes a ^bytes b ^bytes c]
  (ensures (= (partial-merge op k (partial-merge op k a b) c)
              (partial-merge op k a (partial-merge op k b c)))))

;; 4. Logical Map Equivalence Across Compaction & Flush (RFC-36 `defequiv`)
(defequiv compaction-preserves-kv-semantics
  [^LsmState db ^bytes k ^i64 snap-seq]
  (requires (lsm-snapshot-pinned? db snap-seq))
  (let [r0 (lsm-get-at db k snap-seq)
        c1 (lsm-compact-step db)]
    (ensures (implies (result-ok? c1)
               (= (result-map (fn [p] (get p 0)) r0)
                  (result-map (fn [p] (get p 0))
                    (lsm-get-at (get (result-unwrap c1) 1) k snap-seq)))))))

;; 5. Crash-Recovery Prefix Atomicity via GhostFS (RFC-40) & MemFS (RFC-77)
(defcontract kv-crash-recovery-prefix
  [^MemFS fs0 ^(Vec KvBatch) batches ^i64 crash-step]
  (ensures
    (let [crashed (memfs-crash-at (run-batches fs0 batches) crash-step)
          recovered (kv-open memfs-backend crashed (lsm-config-default))]
      (and (result-ok? recovered)
           (exists [prefix-len (range 0 (+ 1 (vec-len batches)))]
             (= (model (result-unwrap recovered))
                (apply-batches-to-map (map-empty) batches prefix-len)))))))
```

---

## 6. Example Usage

```clojure
;; Pure end-to-end KV workflow on MemFS: CFs, MergeOp counters, SSI tx & crash test
(defn main []
  (let [fs0 (memfs-new)
        cfg (lsm-config-default)
        db0 (result-unwrap (kv-open memfs-backend fs0 cfg))
        db1 (result-unwrap (kv-create-cf db0 (CfConfig "counters" cfg (Some (merge-op-i64-add)))))
        db2 (result-unwrap (kv-put db1 (str->bytes "user:1") (str->bytes "alice")))
        db3 (result-unwrap (kv-merge db2 "counters" (str->bytes "views") (encode-i64 5)))
        db4 (result-unwrap (kv-merge db3 "counters" (str->bytes "views") (encode-i64 7)))
        db5 (result-unwrap (kv-flush db4 "counters"))
        res (result-unwrap (kv-cf-get db5 "counters" (str->bytes "views")))]
    (assert (= (decode-i64 (option-unwrap (get res 0))) 12))
    (println "RFC83_KV_OK")))
```

---

## 7. Testing & Verification Plan

1. **Facade & Column Family Isolation Tests:** Verify writes/deletes/scans in CF `"a"` never leak into CF `"b"`, atomic `KvBatch` spanning 3 CFs survives `MemFS` crash injection without partial visibility, and `kv-drop-cf` reclaims all dropped SSTables after snapshot release.
2. **Merge Operator Law & Compaction Folding Tests:** Property-test associativity of `merge-op-i64-add`, `merge-op-bytes-append`, and `merge-op-lww-register`; verify identical read results before flush, after flush, and after partial/full compaction with active snapshots.
3. **Secondary Index Consistency Tests:** Perform 2,000 random puts, overwrites, deletes, and SSI transactions on a primary CF with 2 secondary indexes; assert exact bijection between `kv-scan` on primary CF and `kv-index-scan` on each index CF.
4. **Formal Verification Pipeline (`wilo verify`):** Discharge `definv Version`, `merge-op-associative`, `compaction-preserves-kv-semantics`, and bounded `kv-crash-recovery-prefix` via RFC-12..RFC-40 verification backends.
5. **End-to-End WASI Persistence & Smoke Benchmark:** Ship `examples/kv_store.wilo` printing `RFC83_KV_OK` and `bench/micro_tests/lsm_kv.wilo` measuring point-read, sequential-scan, and write-throughput under `wasmtime`.
