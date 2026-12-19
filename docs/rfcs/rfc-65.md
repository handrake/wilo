# RFC-65: MVCC Internal Keys, WriteBatches, and Functional MemTable (`std/memtable.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-54 (`docs/rfcs/rfc-54.md`), RFC-55 (`docs/rfcs/rfc-55.md`), RFC-59 (`docs/rfcs/rfc-59.md`), RFC-61 (`docs/rfcs/rfc-61.md`), RFC-62 (`docs/rfcs/rfc-62.md`), RFC-64 (`docs/rfcs/rfc-64.md`)
- **Target:** Complete purely functional MVCC `InternalKey`, `WriteBatch`, `MemTable`, and `MemTableStack` (`std/memtable.wilo`) ready for LSM WAL and SSTable integration

---

## 1. Summary

RFC-65 brings Phase 1 (zero-copy `BytesView`, order-preserving key encoding, `array-builder`, `OrdCursor`) and Phase 2 (`BTreeMap`, `ArtMap`, `BTreeBuilder`) together into the complete in-memory write layer of a purely functional LSM-tree KV engine: **`std/memtable.wilo`**.

Every concept that traditional C++/Rust engines (RocksDB, Pebble, LevelDB) implement with lock-free skip lists, atomic pointers, and manual reference counting becomes a **100% pure immutable Wilo value**:
1. **`InternalKey` & `ValueKind`:** MVCC keys `(user-key, seqno, kind)` (`KindPut | KindDelete | KindMerge | KindSingleDelete`) encoded via RFC-55 so unsigned `bytes` order sorts `(user-key ASC, seqno DESC, kind DESC)` natively.
2. **`WriteBatch` & `WriteBatchBuilder`:** Immutable atomic mutation batches with deterministic sequential `seqno` assignment.
3. **`MemTable` & `MemSnapshot`:** Purely functional MemTable backed by either `(BTreeMap bytes MemValue)` (RFC-61, default) or `(ArtMap MemValue)` (RFC-62, prefix-optimized), tracking exact entry count, approximate byte footprint, and `min-seqno`/`max-seqno`, with **O(1) snapshots**, batch ingestion via RFC-64, MVCC point reads (`memtable-get-at`), and seekable MVCC range cursors (`memtable-cursor-at`).
4. **`MemTableStack`:** Pure immutable `(active, immutables)` rotation stack—rotating a full MemTable into the immutable flush queue is an `O(1)` pure value transition with zero locks and zero copying.

### Goals
- Preserve 100% pure immutability: snapshots, active MemTables, immutable flush MemTables, and write batches are all plain WasmGC values with `O(1)` snapshot capture.
- Guarantee strict MVCC snapshot isolation: a reader at `read_seqno` sees the exact newest version with `seqno <= read_seqno`, never observing concurrent/future writes (`seqno > read_seqno`) or unapplied partial batches.
- Support both `BTreeMap` (general-purpose, batch-accelerated via RFC-64) and `ArtMap` (shared-prefix workloads) behind a single uniform `MemTable` API.
- Expose raw `(OrdCursor InternalKey MemValue)` cursors directly consumable by RFC-60's `KMergeCursor` and future Phase 3 SSTable flush builders.

### Non-Goals
- Write-Ahead Log (WAL) persistence and crash recovery (Phase 3).
- On-disk SSTable encoding, Bloom filters, or background compaction scheduling (Phase 3/4).
- User-defined merge-operator evaluation (RFC-65 collects `KindMerge` operands in newest-to-oldest order and returns them to the caller's merge operator).

---

## 2. Motivation for Functional KV / LSM / MemTable

In conventional mutable LSM engines, a `MemTable` is an inline-allocated concurrent skiplist wrapped in reference-counted handles so background flushes and long-running MVCC snapshots don't read freed memory. In Wilo on WasmGC:
- **Structural sharing replaces concurrent skiplists:** Updating the active `MemTable` produces a new `MemTable` root in `O(log₃₂ n)` (or `O(M + T log n)` for batches via RFC-64) while leaving every captured `MemSnapshot` completely untouched.
- **Zero-copy rotation:** Freezing an active `MemTable` when `approx-bytes >= write-buffer-limit` simply prepends the existing `MemTable` value onto `immutables` and installs `(memtable-empty ...)` as the new `active`—no freeze lock, no memory barrier, and no copying.
- **Order-preserving `InternalKey` encoding:** Encoding `(user-key ASC, seqno DESC, kind DESC)` into canonical RFC-55 `bytes` lets both `BTreeMap` and `ArtMap` use Wilo's monomorphized Wasm `$bytes_cmp` directly with zero closure indirection, and ensures the newest visible version for any `(user_key, read_seqno)` is always the **very first entry** reached by `seek-ge(encode(user_key, read_seqno, MAX_KIND))`!

---

## 3. Data Representation & WasmGC Layout

### 3.1 MVCC Internal Key Encoding

An `InternalKey` encodes into canonical `bytes` via RFC-55 as:

```text
[ escaped_user_key (RFC-55 null-escaped) | 0x00 0x00 | ~( (seqno << 8) | kind_tag ) (8B big-endian) ]
```

- **Why escaped user key?** Plain concatenation `user_key || trailer` breaks order when one key is a prefix of another (e.g., `"a"` vs `"a\x00"`). RFC-55's byte-escaped terminator ensures `user_key_1 < user_key_2` always sorts before comparing trailers, regardless of embedded `0x00`/`0xFF` bytes.
- **Why bitwise-inverted `(seqno << 8) | kind_tag` in big-endian?** Higher `seqno` (newer writes) yield smaller unsigned big-endian bytes, so ascending `bytes` order is strictly `(user_key ASC, seqno DESC, kind DESC)`. Valid `seqno` values occupy `0 <= seqno <= (1 << 55) - 1`; `kind_tag` values are `KindDelete = 0`, `KindSingleDelete = 1`, `KindMerge = 2`, `KindPut = 3`.

### 3.2 Wilo Types

```clojure
(deftype ValueKind
  (KindDelete)        ;; tag 0: full tombstone
  (KindSingleDelete)  ;; tag 1: point tombstone for single-version keys
  (KindMerge)         ;; tag 2: associative delta operand
  (KindPut))          ;; tag 3: full value

(defrecord InternalKey
  [^bytes user-key
   ^i64 seqno
   ^ValueKind kind])

(deftype MemValue
  (MemPut bytes)
  (MemDelete)
  (MemMerge bytes)
  (MemSingleDelete))

(deftype MemLookup
  (MemFound bytes)                 ;; resolved Put value at read_seqno
  (MemDeleted)                     ;; shadowed by Delete / SingleDelete tombstone
  (MemNotFound)                    ;; absent at or below read_seqno
  (MemMergeChain (array bytes) (Option bytes))) ;; newest->oldest merge deltas + optional base Put

(deftype WriteOp
  (OpPut bytes bytes)
  (OpDelete bytes)
  (OpMerge bytes bytes)
  (OpSingleDelete bytes))

(defrecord WriteBatch
  [^i64 count
   ^i64 approx-bytes
   ^(array WriteOp) ops])

(defrecord WriteBatchBuilder
  [^(array-builder WriteOp) staged])

(deftype MemBackendKind (BackendBTree) (BackendArt))

(deftype MemBackend
  (MemBTree (BTreeMap bytes MemValue))
  (MemArt (ArtMap MemValue)))

(defrecord MemTable
  [^i64 id
   ^i64 approx-bytes
   ^i64 entry-count
   ^i64 min-seqno
   ^i64 max-seqno
   ^MemBackend backend])

(defrecord MemSnapshot
  [^MemTable table
   ^i64 read-seqno])

(defrecord MemTableStack
  [^MemTable active
   ^(array MemTable) immutables    ;; ordered newest (index 0) -> oldest (index len-1)
   ^i64 next-id
   ^i64 next-seqno
   ^i64 write-buffer-limit
   ^MemBackendKind backend-kind])
```

*(Note: `WriteBatchBuilder` stages `WriteOp`s in an RFC-58 `(array-builder WriteOp)` and computes exact `count` and `approx-bytes` on `write-batch-freeze`, ensuring zero mutable scalar fields outside built-in builders.)*

---

## 4. Public API & Type Signatures

### 4.1 Internal Keys & WriteBatches

| Function | Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `internal-key-encode` | `(fn [InternalKey] bytes)` | `O(L)` | Canonical `(user-key ASC, seqno DESC, kind DESC)` encoding |
| `internal-key-decode` | `(fn [BytesView] (Option InternalKey))` | `O(L)` | Decodes canonical key (`None` if malformed) |
| `internal-key-seek-prefix` | `(fn [bytes i64] bytes)` | `O(L)` | Encodes `(user-key, read-seqno, KindPut)` lower bound for `seek-ge` |
| `write-batch-builder-new` | `(fn [] WriteBatchBuilder)` | `O(1)` | Creates freeze-on-exit batch builder |
| `write-batch-put` | `(fn [WriteBatchBuilder bytes bytes] unit)` | `O(1)` amort. | Appends `(OpPut k v)` (traps if frozen) |
| `write-batch-delete` | `(fn [WriteBatchBuilder bytes] unit)` | `O(1)` amort. | Appends `(OpDelete k)` |
| `write-batch-merge` | `(fn [WriteBatchBuilder bytes bytes] unit)` | `O(1)` amort. | Appends `(OpMerge k delta)` |
| `write-batch-single-delete` | `(fn [WriteBatchBuilder bytes] unit)` | `O(1)` amort. | Appends `(OpSingleDelete k)` |
| `write-batch-freeze` | `(fn [WriteBatchBuilder] WriteBatch)` | `O(M)` | Freezes into immutable `WriteBatch` |

### 4.2 Functional `MemTable` & `MemTableStack`

| Function | Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `memtable-empty` | `(fn [i64 MemBackendKind] MemTable)` | `O(1)` | Empty MemTable with given `id` and backend |
| `memtable-approx-bytes` | `(fn [MemTable] i64)` | `O(1)` | Tracked approximate in-memory byte size |
| `memtable-entry-count` | `(fn [MemTable] i64)` | `O(1)` | Total MVCC internal entries |
| `memtable-seqno-range` | `(fn [MemTable] (Option (tuple i64 i64)))` | `O(1)` | `(Some (min-seqno, max-seqno))` or `(None)` |
| `memtable-put` | `(fn [MemTable bytes bytes i64] MemTable)` | `O(log₃₂ n)` / `O(L)` | Inserts `(OpPut k v)` at `seqno` |
| `memtable-delete` | `(fn [MemTable bytes i64] MemTable)` | `O(log₃₂ n)` / `O(L)` | Inserts tombstone at `seqno` |
| `memtable-apply-batch` | `(fn [MemTable WriteBatch i64] (tuple MemTable i64))` | `O(M log M + T log n)` | Applies batch starting at `base-seqno`; returns `(new-mt, next-seqno)` |
| `memtable-snapshot` | `(fn [MemTable i64] MemSnapshot)` | `O(1)` | Captures immutable `O(1)` snapshot at `read-seqno` |
| `memtable-get-at` | `(fn [MemTable bytes i64] MemLookup)` | `O(log₃₂ n)` / `O(L)` | Point lookup visible at `read-seqno` |
| `memtable-cursor` | `(fn [MemTable] (OrdCursor InternalKey MemValue))` | `O(log₃₂ n)` / `O(L)` | Raw internal cursor (for flush / RFC-60 `KMergeCursor`) |
| `memtable-cursor-at` | `(fn [MemTable i64] (OrdCursor bytes bytes))` | `O(log₃₂ n)` / `O(L)` | MVCC user-key cursor visible at `read-seqno` (skips future versions, shadowed versions, and tombstones) |
| `memtable-stack-new` | `(fn [i64 MemBackendKind] MemTableStack)` | `O(1)` | New stack with `write-buffer-limit` bytes |
| `memtable-stack-apply-batch` | `(fn [MemTableStack WriteBatch] (tuple MemTableStack i64))` | `O(M log M + T log n)` | Applies batch atomically, auto-rotating `active` into `immutables` if over limit; returns `(new-stack, commit-seqno)` |
| `memtable-stack-rotate` | `(fn [MemTableStack] MemTableStack)` | `O(1)` | Purely rotates `active` to head of `immutables` |
| `memtable-stack-drop-flushed` | `(fn [MemTableStack i64] MemTableStack)` | `O(k)` | Removes flushed immutable `MemTable` matching `id` |
| `memtable-stack-get-at` | `(fn [MemTableStack bytes i64] MemLookup)` | `O(k * C_get)` | Searches `active`, then `immutables[0..k-1]`, resolving merge chains across layers |
| `memtable-stack-cursors` | `(fn [MemTableStack] (array (OrdCursor InternalKey MemValue)))` | `O(k)` | Returns newest→oldest raw cursors ready for RFC-60 `kmerge-new` |

---

## 5. Complexity & Pure-Functional Invariants

1. **Atomic batch visibility:** Applying a `WriteBatch` of `M` ops assigns contiguous sequence numbers `base .. base + M - 1` and updates the `MemTable` in a single persistent step (via RFC-64 `btree-apply-sorted-batch` for `BackendBTree`). Readers at `read_seqno < base` observe **none** of the batch; readers at `read_seqno >= base + M - 1` observe **all** of it, with later intra-batch ops automatically shadowing earlier ones on the same key.
2. **Monotonic sequence numbers:** Within a `MemTableStack`, `next-seqno` strictly increases; every immutable `MemTable` has `max-seqno < active.min-seqno` (strict chronological partitioning across rotated tables).
3. **Zero-copy `O(1)` snapshots & rotation:** Both `memtable-snapshot` and `memtable-stack-rotate` allocate only a tiny wrapper struct (`O(1)` time and space), never copying entries.
4. **Approximate byte accounting:** `approx-bytes` accumulates `bytes-len(user-key) + bytes-len(val) + 32` (internal key trailer + node overhead) monotonically per inserted entry, providing deterministic flush triggers.

---

## 6. Example Usage

```clojure
;; Run with: wilo run std/option.wilo std/bytes_view.wilo std/encoding.wilo std/stream.wilo \
;;             std/btree.wilo std/art.wilo std/btree_builder.wilo std/memtable.wilo examples/memtable.wilo

(defn main []
  (let [s0 (memtable-stack-new 65536 (BackendBTree))
        wb1 (let [b (write-batch-builder-new)]
              (write-batch-put b (bytes-from-str "acct:1") (bytes-from-str "100"))
              (write-batch-put b (bytes-from-str "acct:2") (bytes-from-str "200"))
              (write-batch-freeze b))
        r1 (memtable-stack-apply-batch s0 wb1)
        s1 (get r1 0)
        seq1 (get r1 1)
        wb2 (let [b (write-batch-builder-new)]
              (write-batch-put b (bytes-from-str "acct:1") (bytes-from-str "150"))
              (write-batch-delete b (bytes-from-str "acct:2"))
              (write-batch-freeze b))
        r2 (memtable-stack-apply-batch s1 wb2)
        s2 (get r2 0)
        seq2 (get r2 1)]
    ;; MVCC read at older snapshot seq1 against the latest stack s2!
    (assert (= (memtable-stack-get-at s2 (bytes-from-str "acct:1") seq1)
               (MemFound (bytes-from-str "100"))))
    (assert (= (memtable-stack-get-at s2 (bytes-from-str "acct:2") seq1)
               (MemFound (bytes-from-str "200"))))
    ;; MVCC read at newer snapshot seq2
    (assert (= (memtable-stack-get-at s2 (bytes-from-str "acct:1") seq2)
               (MemFound (bytes-from-str "150"))))
    (assert (= (memtable-stack-get-at s2 (bytes-from-str "acct:2") seq2)
               (MemDeleted)))
    (println "RFC65_OK")))
```

---

## 7. Testing & Verification Plan

1. **InternalKey ordering tests (`tests/storage_memtable.rs`):**
   - Round-trip `internal-key-encode` / `internal-key-decode` with empty keys, embedded `0x00`/`0xFF` bytes, `seqno = 0`, `seqno = (1 << 55) - 1`, and all 4 `ValueKind` tags.
   - Verify lexicographic byte ordering strictly satisfies `(user-key ASC, seqno DESC, kind DESC)` across prefix-related keys (`"a"`, `"a\x00"`, `"ab"`).
2. **MVCC isolation & batch atomicity tests:**
   - Apply 50 overlapping `WriteBatch`es containing intra-batch overwrites, puts, deletes, single-deletes, and merges; verify `memtable-get-at` and `memtable-cursor-at` return identical historical views at every `seqno` checkpoint.
   - Run the full suite identically against both `(BackendBTree)` and `(BackendArt)` and assert bit-for-bit identical MVCC query results.
3. **Stack rotation & flush lifecycle tests:**
   - Configure small `write-buffer-limit` (e.g., 512 bytes), ingest 500 batches triggering 10+ rotations, verify `memtable-stack-get-at` across `active` + `immutables`, verify cross-table `MemMergeChain` resolution, and test `memtable-stack-drop-flushed` while earlier `MemTableStack` snapshots remain readable.
4. **End-to-end Phase 2 integration test:** Feed `memtable-stack-cursors` into RFC-60 `kmerge-new` and verify full sorted internal-key stream matches an independent reference oracle.
5. **Benchmarks:** Add `bench/micro_tests/memtable_ingest.wilo` measuring 50k `WriteBatch` ingestion and MVCC point/range read throughput for both `BackendBTree` and `BackendArt`.
