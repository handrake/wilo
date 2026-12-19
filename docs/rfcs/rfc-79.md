# RFC-79: Streaming Pure Compaction Executor and Snapshot-Safe File GC (`std/compaction.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-60 (`docs/rfcs/rfc-60.md`), RFC-69 (`docs/rfcs/rfc-69.md`), RFC-75 (`docs/rfcs/rfc-75.md`), RFC-76 (`docs/rfcs/rfc-76.md`), RFC-78 (`docs/rfcs/rfc-78.md`)
- **Target:** Pure-Wilo streaming compaction executor and snapshot-safe obsolete file collector in `std/compaction.wilo` (zero compiler changes)

---

## 1. Summary

RFC-78 decides *what* to compact; RFC-79 implements **`std/compaction.wilo`** to **execute** a `CompactionJob` as a pure, streaming state transition over RFC-72's `(StorageBackend s)` and to safely reclaim obsolete SSTables without ever violating active MVCC snapshots.

Compaction opens a streaming multi-way merge via RFC-60 `KMergeCursor` over all input SSTables and RFC-69 `RangeDelTable` tombstones, preserves every version needed by live MVCC snapshots, elides shadowed versions and bottommost tombstones, cuts output SSTables at target file sizes and grandparent overlap boundaries via RFC-75 `sstable-build`, and returns a `(CompactionResult)` containing a `VersionEdit` (RFC-76) and candidate obsolete file IDs—never mutating any live `Version` in place.

### Goals
- **Streaming O(k) memory footprint:** Process arbitrarily large compactions using RFC-60 `KMergeCursor` without materializing input SSTables into WasmGC memory.
- **Snapshot-stripe MVCC correctness:** Retain the newest version of each user key within every active snapshot stripe `(s_{i-1}, s_i]`, safely dropping shadowed versions inside the same stripe and dropping tombstones only when `is_bottommost` and `seqno <= min_snapshot_seqno`.
- **Range-tombstone aware filtering:** Evaluate RFC-69 `RangeDelTable` coverage during streaming so point keys covered by a newer range deletion in the same snapshot stripe are dropped on the fly, and retain only range tombstones still needed by deeper levels or active snapshots.
- **Grandparent-aware output splitting:** Rotate to a fresh output `.sst` when the builder reaches `output_target_size` **or** accumulated overlap with `grandparent_files` exceeds `max_grandparent_overlap`, keeping key splits cleanly aligned with user-key boundaries (never splitting versions of the same `user_key` across two output SSTables!).
- **Snapshot-safe pure file GC:** Compute the exact live file set across the current `Version` and all pinned `Snapshot` versions before unlinking any file.

### Non-Goals
- Choosing compaction jobs or scoring levels (RFC-78).
- Rewriting or garbage-collecting external `.blob` value-log files (RFC-80).
- Committing `VersionEdit` to `MANIFEST` or coordinating WAL rotation (RFC-81).

---

## 2. Motivation for Functional Compaction & Snapshot-Safe GC

In mutable LSM engines (LevelDB/RocksDB), compaction threads race against concurrent readers, requiring reference-counted `Version` pointers, mutex-protected `pending_outputs` sets, and fragile destructor hooks to unlink files.

In Wilo's purely immutable architecture:
1. **Atomic copy-on-write outputs:** Compaction only writes **new** immutable `.sst` files (assigned monotonically increasing `file_id`s) and produces a `VersionEdit`. If a crash occurs mid-compaction before `MANIFEST` commits, the live `Version` is completely untouched and orphaned temp files are cleaned on next GC sweep.
2. **Exact pure liveness reachability:** Because `VersionSet` and all open `Snapshot`s are immutable values, `gc-live-files` is a pure set union over their referenced SSTable and Blob file IDs—eliminating use-after-free file unlinks by construction.
3. **Zero-rewrite trivial move:** When `job.is_trivial_move` is `true`, `compaction-run` performs zero disk reads/writes and returns a metadata-only `VersionEdit` moving the single `SstMeta` from `source_level` to `target_level`.

---

## 3. Data Representation & Execution Architecture

### 3.1 Result, Error & GC Types

```clojure
(deftype CompactionError
  (CompactIo IoError)
  (CompactCorrupt str)
  (CompactInvalidJob str))

(defrecord CompactionStats
  [^i64 bytes_read
   ^i64 bytes_written
   ^i64 records_in
   ^i64 records_out
   ^i64 records_dropped
   ^i64 tombstones_dropped
   ^i64 files_created
   ^i64 files_deleted
   ^bool was_trivial_move])

(defrecord CompactionResult
  [^VersionEdit edit
   ^(Vec i64) obsolete_file_ids
   ^i64 next_file_id
   ^CompactionStats stats])

(defrecord GcPlan
  [^(OrdSet i64) live_sst_ids
   ^(OrdSet i64) live_blob_ids
   ^(Vec i64) delete_sst_ids
   ^(Vec i64) delete_blob_ids])
```

### 3.2 Snapshot-Stripe MVCC Filtering State Machine

Let `snapshots : (Vec i64)` be the strictly ascending sequence numbers of all currently open MVCC snapshots (empty if none are open). Each record's `seqno` maps to a **snapshot stripe** via `compaction--stripe(seqno, snapshots)`:
- Returns the smallest snapshot `s_i >= seqno`, or `i64::MAX` if `seqno` is newer than all snapshots.
- Let `earliest_snap = if empty(snapshots) then i64::MAX else snapshots[0]`.

As `KMergeCursor` yields `(InternalKey user_key seqno kind, value)` in **ascending `user_key`, descending `seqno`** order, the pure fold maintains `CompactStreamState`:
- `last_user_key : (Option bytes)`
- `last_stripe : i64`
- `has_put_in_stripe : bool` (whether a newer `Put` or `Delete` already shadowed this stripe)

For each incoming record `(k, seq, kind, val)`:
1. **New user key (`k != last_user_key`):** Reset `last_stripe = -1`, `has_put_in_stripe = false`.
2. **Determine stripe:** `stripe = compaction--stripe(seq, snapshots)`.
3. **Range tombstone check:** Query merged RFC-69 `RangeDelTable` for the newest range tombstone covering `k` with `rt_seqno > seq` and `compaction--stripe(rt_seqno, snapshots) == stripe`. If found, **drop** the record (increment `records_dropped`).
4. **Same-stripe shadowing:** If `stripe == last_stripe` and `has_put_in_stripe` is `true`, **drop** the record (a newer `Put` or `Delete` in the same snapshot stripe completely shadows it).
   - *Merge operator exception:* If `kind == Merge` (RFC-83), do not treat `Merge` as terminating older versions until a base `Put`/`Delete` is reached; either emit the operand or fold via the optional `MergeOp` partial-merge function.
5. **Bottommost tombstone elision:** If `kind == Delete`, `job.is_bottommost == true`, and `seq <= earliest_snap`, **drop** the tombstone (increment `tombstones_dropped`) and set `has_put_in_stripe = true` so older versions in this stripe are also dropped.
6. **Emit record:** Append `(InternalKey k seq kind, val)` to the active `SstBuilder`, update `last_stripe = stripe`, and set `has_put_in_stripe = (kind != Merge)`.

### 3.3 Output File Splitting & User-Key Atomic Boundaries

Output splitting is checked **only when `k != last_user_key`** (never mid-`user_key`), guaranteeing that all MVCC versions of a single `user_key` stay inside the same output SSTable:
- Rotate the current `SstBuilder` (finalizing it via `sstable-finish` and opening `next_file_id + 1`) when either:
  1. `builder_estimated_bytes >= job.output_target_size`, OR
  2. `accumulated_grandparent_overlap >= job.max_grandparent_overlap` (tracking a monotonic cursor across `job.grandparent_files`).
- Each finalized output SSTable receives the clipped subset of surviving `RangeTombstone`s overlapping its `[min_key, max_key]` (dropping range tombstones when `is_bottommost` and `rt_seqno <= earliest_snap`).

### 3.4 Snapshot-Safe File Garbage Collection

```clojure
;; Pure reachability: a file is safe to delete iff it appears in NONE of
;; the live Version or any pinned Snapshot's Version.
(defn ^pure gc-plan-from-versions
  [^Version current ^(Vec Version) pinned_versions ^(Vec i64) disk_sst_ids ^(Vec i64) disk_blob_ids]
  -> GcPlan ...)
```

`gc-sweep-obsolete` iterates `plan.delete_sst_ids` and `plan.delete_blob_ids` over `(StorageBackend s)`, unlinking each file via `storage-remove` and threading the updated backend state `s`.

---

## 4. Public API & Type Signatures

Module: `std/compaction.wilo` (internal helpers use `compaction--*`; all records destructured via `match`).

| Function | Polymorphic Type | Semantics |
| :--- | :--- | :--- |
| `compaction-run` | `forall s. (fn [(StorageBackend s) s CompactionJob (Vec i64) i64 SstBuildConfig] (Result (tuple CompactionResult s) CompactionError))` | Executes `job` (trivial move or streaming K-way merge), writing new SSTables and returning `VersionEdit` + obsolete IDs |
| `compaction-run-trivial-move` | `(fn [CompactionJob] CompactionResult)` | Pure zero-I/O metadata-only promotion producing a `VersionEdit` |
| `compaction-stripe` | `(fn [i64 (Vec i64)] i64)` | Pure helper mapping `seqno` to its enclosing snapshot stripe boundary |
| `compaction-should-split?` | `(fn [i64 i64 i64 i64] bool)` | Pure check for target-size or grandparent-overlap output rotation |
| `gc-live-files` | `(fn [Version (Vec Version)] (tuple (OrdSet i64) (OrdSet i64)))` | Pure union of all live SSTable IDs and Blob IDs across current + pinned versions |
| `gc-plan-from-versions` | `(fn [Version (Vec Version) (Vec i64) (Vec i64)] GcPlan)` | Pure diff between on-disk file IDs and live reachable file IDs |
| `gc-sweep-obsolete` | `forall s. (fn [(StorageBackend s) s GcPlan] (Result (tuple i64 s) CompactionError))` | Unlinks all obsolete SST/Blob files via backend, returning count removed and new state `s` |

---

## 5. Correctness, Complexity & Pure-Functional Invariants

1. **Snapshot preservation theorem:** For every active snapshot `S` with sequence number `s_i` and every `user_key k`, the visible value of `k` at `s_i` in the post-compaction `Version` is identical to its value in the pre-compaction `Version`. (Directly verified via RFC-36 `defequiv` in RFC-83.)
2. **User-key co-location:** Because output rotation occurs strictly between distinct `user_key`s, no two output SSTables in `target_level` ever share a `user_key`—preserving strict disjointness (`max_key(F_j) < min_key(F_{j+1})`).
3. **No premature deletion:** `gc-sweep-obsolete` only unlinks files absent from `(gc-live-files current pinned_versions)`. Any open `Snapshot` retains its `Version` immutably, making dangling SSTable reads impossible.
4. **Streaming complexity:** For `K` input files containing `N` total records and `R` range tombstones, execution takes `O(N log K + R log R)` CPU time and `O(K * block_size + R)` WasmGC heap memory, completely independent of total input bytes.
5. **Tail-recursive merge loop:** The streaming fold over `KMergeCursor` compiles to Wasm `return_call`, ensuring constant call-stack depth even across millions of compacted keys.

---

## 6. Example Usage

```clojure
;; Pure compaction execution + snapshot-safe GC over MemFS or WASI backend
(defn run-planned-compaction [backend fs-state ver job snap-seqs next-fid sst-cfg pinned-vers]
  (result-and-then
    (fn [pair]
      (match pair
        [(tuple (CompactionResult edit obsolete _ stats) fs1)
         (let [ver1 (version-apply-edit ver edit)
               plan (gc-plan-from-versions ver1 pinned-vers obsolete (vec-empty))]
           (result-map
             (fn [gc-pair]
               (match gc-pair
                 [(tuple deleted-cnt fs2) (tuple ver1 stats deleted-cnt fs2)]))
             (gc-sweep-obsolete backend fs1 plan)))]))
    (compaction-run backend fs-state job snap-seqs next-fid sst-cfg)))
```

---

## 7. Testing & Verification Plan

1. **Snapshot-stripe retention tests:** Compact keys with versions at `seq = 10, 20, 30, 40` under snapshot sets `[]`, `[15]`, `[15, 35]`, and `[10, 20, 30, 40]`; assert exact retained versions and dropped counts.
2. **Bottommost tombstone elision tests:** Verify point `Delete` and `RangeTombstone` entries are dropped iff `is_bottommost == true` and `seq <= earliest_snap`, and retained otherwise (preventing resurrection of keys in deeper levels).
3. **Range-tombstone shadowing tests:** Verify point entries covered by a newer `RangeTombstone` in the same stripe are dropped, while entries in an older snapshot stripe survive.
4. **Output boundary & user-key atomic split tests:** Force tiny `output_target_size` (e.g., 256 bytes) with multi-version keys and assert every output SSTable is strictly disjoint and never splits a `user_key` across files.
5. **Trivial-move & snapshot-safe GC tests:** Verify trivial move performs zero backend reads/writes; pin an old `Version` in `pinned_versions`, run GC, assert pinned SSTables survive until unpinned, then verify complete reclamation on the subsequent GC pass.
