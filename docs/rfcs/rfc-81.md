# RFC-81: Functional LSM-Tree Engine Core (`std/lsm.wilo`): Read Path, Write Path, Flush, and Backpressure

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-60 (`docs/rfcs/rfc-60.md`), RFC-65 (`docs/rfcs/rfc-65.md`), RFC-68 (`docs/rfcs/rfc-68.md`), RFC-69 (`docs/rfcs/rfc-69.md`), RFC-73 (`docs/rfcs/rfc-73.md`), RFC-75 (`docs/rfcs/rfc-75.md`), RFC-76 (`docs/rfcs/rfc-76.md`), RFC-79 (`docs/rfcs/rfc-79.md`), RFC-80 (`docs/rfcs/rfc-80.md`)
- **Target:** Pure-Wilo functional LSM-tree state machine (`(LsmState s)`) implementing crash recovery, write/flush/compaction transitions, MVCC reads/scans, and explicit backpressure in `std/lsm.wilo` (zero compiler changes)

---

## 1. Summary

RFC-81 assembles all lower-layer storage primitives—`MemTable` (RFC-65), `Cache` (RFC-68), `RangeDelTable` (RFC-69), `WAL` (RFC-73), `SSTable` (RFC-75), `VersionSet` / `MANIFEST` (RFC-76), `Compaction` (RFC-78, RFC-79), and `VLog` (RFC-80)—into Wilo's core functional storage engine: **`std/lsm.wilo`**.

Rather than hiding mutable state behind locks and background worker threads, the entire LSM engine is an immutable persistent value **`(LsmState s)`** parameterized over RFC-72's `(StorageBackend s)`. Every operation is a pure state transition:

```clojure
(op db args...) -> (Result (tuple result new_db) DbError)
```

Backpressure, flushes, and compactions are represented as **explicit data** (`WriteStatus`) rather than implicit thread sleeps, enabling deterministic scheduling, zero-cost unit/crash testing on `MemFS` (RFC-77), and direct formal verification (RFC-83).

### Goals
- **Deterministic Open & Crash Recovery:** Read `CURRENT` → replay `MANIFEST` into `VersionSet` → replay all WAL files with `log_number >= version.log_number` into `active_mem`, restoring `next_seqno` without data loss.
- **Atomic Write Path:** Assign monotonic `seqno`, append `WriteBatch` to WAL (with optional `fsync`), apply purely to `active_mem`, freeze into `immutables` when crossing `memtable_bytes_limit`, and return an explicit `WriteStatus`.
- **Complete MVCC Read Path:** Resolve point lookups at any `read_seqno` across `active_mem` → `immutables` (newest to oldest) → `L0` SSTables (newest to oldest, filtered by min/max key + Bloom/Ribbon filter) → `L1..Ln` binary-searched SSTables, checking `RangeDelTable` tombstones, updating the pure RFC-68 `block_cache`, and transparently dereferencing `BlobPtr` via RFC-80 `vlog-read`.
- **Unified MVCC Range Scans:** Stream sorted user keys in `[lo, hi]` via RFC-60 `KMergeCursor` with snapshot deduplication and range-tombstone suppression.
- **Explicit Cooperative Backpressure:** Return `(WriteOk)`, `(NeedsFlush n)`, `(NeedsCompaction score)`, or `(Stalled reason)` so callers (or RFC-83's facade) schedule `lsm-flush-oldest` and `lsm-compact-step` deterministically.

### Non-Goals
- Multi-threaded background thread pools or OS-level sleeping (WasmGC/WASI Preview 1 is single-threaded; callers drive maintenance explicitly or via cooperative scheduling).
- Multi-key optimistic/SSI transactions (RFC-82) or Column Families / Merge Operator facade (RFC-83).

---

## 2. Motivation for a Pure State-Machine LSM Core

Traditional LSM implementations (RocksDB, Pebble, LevelDB) rely on intricate lock hierarchies (`DBMutex`, `SuperVersion` thread-local caches, condition variables for write stalls). In Wilo:
1. **Free `O(1)` point-in-time state:** Capturing `active_mem`, `immutables`, and `version` is a constant-time pointer copy of persistent WasmGC structures—no `SuperVersion` refcounting or mutex contention.
2. **Deterministic stall handling:** Returning `(Stalled (TooManyImmutables n))` or `(NeedsFlush n)` makes backpressure testable in pure unit tests and avoids hidden latency spikes during latency-sensitive requests.
3. **Unified `MemFS` and WASI execution:** Parameterizing `(LsmState s)` over `(StorageBackend s)` means the **exact same compiled engine code** runs both against real WASI Preview 1 files (RFC-9) and against RFC-77's pure in-memory `MemFS` crash-injection simulator.

---

## 3. Data Representation & State Transition Architecture

### 3.1 Core Engine Types

```clojure
(defrecord LsmConfig
  [^i64 memtable_bytes_limit      ;; e.g. 4 MiB (4194304)
   ^i64 max_immutable_memtables   ;; e.g. 4 before Stalled
   ^bool sync_wal                 ;; true = fsync every WriteBatch
   ^CompactionConfig compaction
   ^BlobConfig blob
   ^i64 block_cache_bytes         ;; e.g. 32 MiB
   ^SstBuildConfig sst_build])

(deftype StallReason
  (TooManyImmutables i64)
  (L0StopTrigger i64))

(deftype WriteStatus
  (WriteOk)
  (NeedsFlush i64)                ;; count of immutable memtables pending flush
  (NeedsCompaction i64)           ;; L0 file count or highest level needing work
  (Stalled StallReason))          ;; caller MUST flush/compact before further writes

(deftype DbError
  (DbIo IoError)
  (DbCorrupt str)
  (DbWalErr str)
  (DbCompactionErr CompactionError)
  (DbBlobErr BlobError)
  (DbStalled StallReason)
  (DbClosed))

(defrecord FrozenMem
  [^i64 wal_file_id
   ^MemTable mem])

(defrecord LsmState [s]
  [^(StorageBackend s) backend
   ^s fs_state
   ^LsmConfig config
   ^MemTable active_mem
   ^(Vec FrozenMem) immutables    ;; FIFO queue: index 0 is oldest pending flush
   ^WalWriter wal
   ^i64 active_wal_id
   ^VersionSet version_set
   ^(Cache BlockKey BytesView) block_cache
   ^i64 next_seqno
   ^(OrdMap i64 Version) pinned_snapshots ;; snapshot_id -> pinned Version
   ^(OrdMap i64 i64) snapshot_seqnos      ;; snapshot_id -> read_seqno
   ^bool closed])
```

### 3.2 Open & Recovery Pipeline (`lsm-open`)

1. Check for `CURRENT` via `backend`. If absent (fresh database), allocate initial `MANIFEST-000001`, write initial empty `VersionEdit`, atomically rename `CURRENT.tmp → CURRENT`, and open `000002.wal`.
2. If present, call `manifest-recover` (RFC-76) to reconstruct `VersionSet` (`current_version`, `next_file_id`, `last_seqno`, `log_number`).
3. Enumerate WAL files with `wal_id >= version.log_number` in ascending `wal_id` order and replay every valid framed `WriteBatch` (RFC-73) into `active_mem`, discarding only a partial trailing record from an incomplete crash write.
4. Set `next_seqno = (+ 1 (max version.last_seqno max_replayed_seqno))` and open a fresh WAL file `next_file_id` for new writes.

### 3.3 Write Path & MemTable Rotation (`lsm-write-batch`)

1. Reject immediately if `closed` (`DbClosed`) or if `lsm-backpressure-status` returns `(Stalled reason)` (`DbStalled reason`).
2. Assign `base_seq = next_seqno` for the `n` operations in `WriteBatch` (`seqno`s `base_seq .. base_seq + n - 1`).
3. Append the batch atomically as a single CRC32C-framed record to `wal` (calling `storage-sync` if `config.sync_wal == true`).
4. Apply the batch purely to `active_mem` → `active_mem1`.
5. **Freeze check:** If `(memtable-approx-bytes active_mem1) >= config.memtable_bytes_limit`:
   - Push `(FrozenMem active_wal_id active_mem1)` onto `immutables`.
   - Reset `active_mem2 = (memtable-empty)` and open a new WAL file `new_wal_id`.
6. Compute `status = (lsm-backpressure-status state2)` and return `(Ok (tuple (tuple (+ base_seq (- n 1)) status) state2))`.

### 3.4 Flush (`lsm-flush-oldest`) & Compaction (`lsm-compact-step`)

- **`lsm-flush-oldest`:** Pops oldest `(FrozenMem wal_id mem)` from `immutables` (or freezes `active_mem` if `immutables` is empty and `active_mem` is non-empty). Streams `mem` into a new L0 `.sst` via `sstable-build` (routing values `>= blob.min_blob_size` to RFC-80 `vlog-append` when enabled), syncs `.sst`/`.blob`, commits `VersionEdit` (adding L0 file + advancing `log_number = next_wal_id`) via `manifest-apply`, and removes the superseded WAL file once committed.
- **`lsm-compact-step`:** Calls `compaction-plan` (RFC-78) on `version_set.current`. If `(Some job)`, collects sorted `snapshot_seqnos`, runs `compaction-run` (RFC-79), commits `result.edit` to `MANIFEST`, runs `gc-plan-from-versions` + `gc-sweep-obsolete` (respecting `pinned_snapshots`), and returns `(Ok (tuple (Some stats) new_state))`.

### 3.5 Point Lookup (`lsm-get-at`) & Unified Range Scan (`lsm-scan-open`)

Point lookup at `read_seqno`:
1. Probe `active_mem` for newest entry of `key` with `seq <= read_seqno` (also checking `active_mem`'s `RangeDelTable`).
2. Probe `immutables` from newest to oldest.
3. Probe `version.levels[0]` SSTables from newest `file_id` to oldest: skip files where `key < min_key || key > max_key` or Bloom/Ribbon filter rejects `key`; load blocks through `block_cache` (returning updated `block_cache`).
4. Probe `version.levels[1..]` via binary search on disjoint `SstMeta` intervals (at most one candidate SSTable per level).
5. On hitting `Put(v)` → return `(Some v)`; on `BlobPtr(raw)` → decode `BlobRef` + `vlog-read` → `(Some v)`; on `Delete` or covering `RangeTombstone` → `(None)`.

---

## 4. Public API & Type Signatures

Module: `std/lsm.wilo` (internal helpers use `lsm--*`; all records destructured via `match`).

| Function | Polymorphic Type | Semantics |
| :--- | :--- | :--- |
| `lsm-config-default` | `(fn [] LsmConfig)` | Balanced defaults (4 MiB memtable, 4 max immutables, Leveled, 32 MiB cache) |
| `lsm-open` | `forall s. (fn [(StorageBackend s) s LsmConfig] (Result (LsmState s) DbError))` | Opens or initializes DB and runs full `MANIFEST` + WAL crash recovery |
| `lsm-close` | `forall s. (fn [(LsmState s)] (Result (LsmState s) DbError))` | Syncs active WAL, closes open handles, marks state closed |
| `lsm-write-batch` | `forall s. (fn [(LsmState s) WriteBatch] (Result (tuple (tuple i64 WriteStatus) (LsmState s)) DbError))` | Atomically persists and applies `WriteBatch`; returns `(commit_seqno, status)` |
| `lsm-put` | `forall s. (fn [(LsmState s) bytes bytes] (Result (tuple WriteStatus (LsmState s)) DbError))` | Convenience single-key `Put` batch |
| `lsm-delete` | `forall s. (fn [(LsmState s) bytes] (Result (tuple WriteStatus (LsmState s)) DbError))` | Convenience single-key `Delete` tombstone batch |
| `lsm-delete-range` | `forall s. (fn [(LsmState s) bytes bytes] (Result (tuple WriteStatus (LsmState s)) DbError))` | Inserts atomic range deletion `[start, end)` |
| `lsm-get` | `forall s. (fn [(LsmState s) bytes] (Result (tuple (Option bytes) (LsmState s)) DbError))` | Reads latest committed value for `key` (updating pure `block_cache`) |
| `lsm-get-at` | `forall s. (fn [(LsmState s) bytes i64] (Result (tuple (Option bytes) (LsmState s)) DbError))` | MVCC point read visible at `read_seqno` |
| `lsm-scan-open` | `forall s. (fn [(LsmState s) (Option bytes) (Option bytes) i64] (Result (tuple LsmScanIter (LsmState s)) DbError))` | Opens streaming MVCC range cursor over `[lo, hi]` at `read_seqno` |
| `lsm-scan-next` | `forall s. (fn [(LsmState s) LsmScanIter] (Result (tuple (Option (tuple bytes bytes LsmScanIter)) (LsmState s)) DbError))` | Advances streaming range cursor one live key-value pair |
| `lsm-flush-oldest` | `forall s. (fn [(LsmState s)] (Result (tuple bool (LsmState s)) DbError))` | Flushes oldest immutable MemTable to L0 + MANIFEST; returns `true` if flushed |
| `lsm-compact-step` | `forall s. (fn [(LsmState s)] (Result (tuple (Option CompactionStats) (LsmState s)) DbError))` | Runs one planned compaction + MANIFEST commit + snapshot-safe GC |
| `lsm-backpressure-status` | `forall s. (fn [(LsmState s)] WriteStatus)` | `^pure` inspection of flush/compaction/stall state |
| `lsm-pin-snapshot` | `forall s. (fn [(LsmState s)] (tuple i64 i64 (LsmState s)))` | `^pure` `O(1)` snapshot registration returning `(snapshot_id, seqno, new_state)` |
| `lsm-unpin-snapshot` | `forall s. (fn [(LsmState s) i64] (LsmState s))` | `^pure` releases snapshot pin so obsolete files can be collected |

---

## 5. Correctness, Complexity & Pure-Functional Invariants

1. **Write-Ahead Durability:** No entry becomes visible in `active_mem` until its `WriteBatch` has been durably appended to `wal`. A crash at any byte boundary recovers an exact prefix of committed `WriteBatch`es.
2. **Monotonic Sequence Numbers:** `next_seqno` strictly increases on every write and survives restarts via `max(manifest.last_seqno, wal.max_seqno) + 1`.
3. **Read-Your-Writes & Cache Transparency:** Updating `block_cache` during `lsm-get` is observationally invisible to KV semantics—`lsm-get` produces the exact same `(Option bytes)` whether the block was cached or fetched from `backend`.
4. **No Silent Stalls:** When `immutables >= max_immutable_memtables` or `L0 >= l0_stop_trigger`, `lsm-write-batch` returns `(Err (DbStalled reason))` deterministically rather than blocking, keeping Wasm execution responsive.
5. **Complexity:** Point writes are `O(log |MemTable|)` + sequential WAL append; point reads are `O(log |MemTable| + |L0| + L * log(N/L))` (typically `1` disk I/O with Bloom/Ribbon filters and block cache); range scan of `R` keys is `O(K log K + R log K)` streaming.

---

## 6. Example Usage

```clojure
;; Cooperative pure LSM write loop with explicit backpressure handling
(defn lsm-put-auto [db key val]
  (result-and-then
    (fn [pair]
      (match pair
        [(tuple status db1)
         (match status
           [(WriteOk) (Ok db1)]
           [(NeedsFlush _)
            (result-map (fn [p] (get p 1)) (lsm-flush-oldest db1))]
           [(NeedsCompaction _)
            (result-map (fn [p] (get p 1)) (lsm-compact-step db1))]
           [(Stalled _)
            (result-and-then
              (fn [p] (result-map (fn [p2] (get p2 1)) (lsm-compact-step (get p 1))))
              (lsm-flush-oldest db1))])]))
    (lsm-put db key val)))
```

---

## 7. Testing & Verification Plan

1. **Differential Oracle Testing:** Run 10,000 random `put`, `delete`, `delete-range`, `batch`, `flush`, `compact`, `get`, and `scan` operations against a reference persistent `(OrdMap bytes bytes)` oracle on RFC-77 `MemFS`, asserting bit-for-bit identical reads and range scans at every step.
2. **Crash-Recovery Matrix (`MemFS`):** Inject crashes at every intermediate write/sync boundary during `lsm-write-batch`, `lsm-flush-oldest`, and `lsm-compact-step` via `memfs-crash-at`; reopen with `lsm-open` and verify zero corruption and exact prefix atomicity.
3. **Backpressure State Transitions:** Configure tiny `memtable_bytes_limit = 512` and `max_immutable_memtables = 2`; verify exact progression `WriteOk → NeedsFlush → Stalled → (flush) → NeedsCompaction → (compact) → WriteOk`.
4. **VLog Integration & Block Cache Verification:** Enable `BlobConfig` (`min_blob_size = 128`), write mixed small/large values across flushes and compactions, verify transparent reads/scans and verify cache hit-rate improvement on repeated point lookups.
5. **End-to-End WASI Persistence Test:** Write dataset via `wilo run --dir <tmp>::.`, exit process, restart a second `wasmtime` process on the same directory, and assert full recovery.
