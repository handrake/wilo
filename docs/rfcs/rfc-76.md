# RFC-76: Immutable `VersionSet`, Level File Catalog, and Atomic MANIFEST Log (`std/manifest.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-63 (`docs/rfcs/rfc-63.md`), RFC-72 (`docs/rfcs/rfc-72.md`), RFC-73 (`docs/rfcs/rfc-73.md`), RFC-75 (`docs/rfcs/rfc-75.md`)
- **Target:** Purely functional LSM `Version` snapshots, `FingerTree`-indexed level catalogs, WAL-framed `MANIFEST-NNNNNN` `VersionEdit` logs, and atomic `CURRENT` pointer updates

---

## 1. Summary

An LSM engine's durable state is not a single file, but an evolving set of immutable `.sst` files organized into levels (`L0`, `L1`, ..., `Ln`), plus monotonic sequence/file counters and the active WAL file number. Every MemTable flush and every compaction atomically adds some `.sst` files and retires others.

RFC-76 defines `std/manifest.wilo`, Wilo's purely functional LSM metadata layer:
- **`FileMeta`:** Immutable descriptor of one `.sst` file (`file-number`, `file-size`, `min-key`, `max-key`, `min-seqno`, `max-seqno`, `has-range-del`).
- **`LevelFiles`:** `L0` holds overlapping SSTables in a persistent `Vec FileMeta`; `L1..Ln` hold strictly non-overlapping, key-sorted SSTables in an RFC-63 **`FingerTree`** annotated with a monoidal `(KeyRangeMeasure)` for `O(log F)` key lookup, `O(1)` total level byte-size queries, and `O(log F)` structural-sharing compaction splices.
- **`Version`:** A completely immutable LSM catalog snapshot—readers and long-running iterators simply hold a `Version` value with zero refcounting or locks.
- **`MANIFEST-NNNNNN` & `CURRENT`:** Incremental `(VersionEdit)` deltas serialized via RFC-73's 32 KiB WAL framing, with atomic `CURRENT` pointer swaps (`CURRENT.tmp` -> `fsync` -> `rename` -> `sync-dir`) on initialization and manifest rollover.

### Goals
- Represent every LSM state transition as a pure function `version-apply-edit : Version -> VersionEdit -> Result Version ManifestError` that validates invariants before any disk write.
- Achieve `O(log F)` point-key file lookup and `O(log F)` compaction file replacement on `L1..Ln` via RFC-63 `FingerTree` structural sharing.
- Reuse RFC-73 WAL framing verbatim for `MANIFEST-NNNNNN` so torn-tail recovery works identically for WAL and Manifest.
- Bound startup recovery time via automatic manifest rollover (snapshotting full `Version` into `MANIFEST-(N+1)` once the current manifest exceeds `manifest-max-bytes`).

### Non-Goals
- Compaction scheduling policies or background compaction execution (higher-level LSM engine RFCs).
- Column families / multiple independent `VersionSet`s in one `MANIFEST` (single default keyspace first).

---

## 2. Motivation for Functional KV/LSM/MemTable

In C++/Rust LSM engines (LevelDB/RocksDB), `VersionSet` is one of the trickiest concurrency subsystems: a doubly-linked list of mutable `Version` structs guarded by mutexes and manual `Ref()`/`Unref()` counters so compactions do not free arrays while snapshots read them.

In Wilo on WasmGC:
- **Zero-Cost Immutable Snapshots:** A `Version` is an ordinary immutable record containing persistent `Vec` and RFC-63 `FingerTree` values. Holding a snapshot for an iterator costs `O(1)` and shares unchanged level subtrees structurally.
- **Clean Separation of Memory GC vs. Disk File GC:** WasmGC reclaims old in-memory `Version` structures automatically, while `version-live-files` computes the exact set of referenced `.sst` file numbers across the current `Version` (and any active snapshot `Version`s) to determine which retired `.sst` files are safe to `storage-unlink`.

---

## 3. On-Disk Binary Layout & WasmGC Data Structures

### 3.1 `VersionEdit` Binary Record Format (Framed Inside RFC-73 WAL)
Each logical record inside `MANIFEST-NNNNNN` is a sequence of `(tag: uvarint, fields...)` items encoded via RFC-55 varints:

| Tag | Meaning | Payload Fields |
| :--- | :--- | :--- |
| `1` | `LogNumber` | `uvarint` (minimum WAL file number still needed for recovery) |
| `2` | `NextFileNumber` | `uvarint` (next allocatable SST/WAL/Manifest number) |
| `3` | `LastSeqno` | `uvarint` (highest committed sequence number) |
| `4` | `DeletedFile` | `level: uvarint`, `file_number: uvarint` |
| `5` | `AddedFile` | `level: uvarint`, `file_number: uvarint`, `file_size: uvarint`, `min_key: len-prefixed bytes`, `max_key: len-prefixed bytes`, `min_seqno: uvarint`, `max_seqno: uvarint`, `has_range_del: u8 (0\|1)` |

### 3.2 `CURRENT` File Format
Plain UTF-8 ASCII text containing the active manifest filename terminated by `\n`, e.g.:
```text
MANIFEST-000007\n
```
Updated exclusively via `storage-write-all-atomic` (`CURRENT.tmp` -> `storage-sync` -> `storage-close` -> `storage-rename` -> `storage-sync-dir`).

### 3.3 WasmGC Data Structures (`std/manifest.wilo`)

```clojure
(defrecord FileMeta
  [^i64 file-number
   ^i64 file-size
   ^InternalKey min-key
   ^InternalKey max-key
   ^i64 min-seqno
   ^i64 max-seqno
   ^bool has-range-del])

;; Monoidal measure for RFC-63 FingerTree on sorted non-overlapping levels L1..Ln
(defrecord KeyRangeMeasure
  [^(Option InternalKey) max-key   ;; rightmost max-key in subtree
   ^i64 total-bytes                ;; sum of file-size in subtree
   ^i64 file-count])               ;; number of FileMeta entries

(deftype LevelFiles
  (Level0 (Vec FileMeta))                           ;; overlapping, newest-first
  (LevelSorted (FingerTree FileMeta KeyRangeMeasure))) ;; non-overlapping, sorted by min-key

(defrecord Version
  [^i64 version-id
   ^(Vec LevelFiles) levels        ;; index 0 = Level0, indices 1..N-1 = LevelSorted
   ^i64 last-seqno
   ^i64 log-number
   ^i64 next-file-number])

(defrecord VersionEdit
  [^(Option i64) log-number
   ^(Option i64) next-file-number
   ^(Option i64) last-seqno
   ^(Vec (tuple i64 FileMeta)) added-files          ;; (level, FileMeta)
   ^(Vec (tuple i64 i64)) deleted-files])           ;; (level, file-number)

(defrecord VersionSet
  [^Version current
   ^i64 manifest-number
   ^WalWriter manifest-writer
   ^i64 manifest-max-bytes])

(deftype ManifestError
  (ManifestIo StorageError)
  (ManifestWal WalError)
  (ManifestCorruptEdit i64 str)
  (ManifestInvariantViolation str)
  (ManifestBadCurrent str))
```

---

## 4. Complete Public API & Type Signatures (`std/manifest.wilo`)

Requires `std/option.wilo`, `std/result.wilo`, `std/vec.wilo`, `std/hashmap.wilo` (RFC-11), `std/encoding.wilo` (RFC-55), `std/fingertree.wilo` (RFC-63), `std/memtable.wilo` (RFC-65), `std/storage.wilo` (RFC-72), `std/wal.wilo` (RFC-73), and `std/sstable.wilo` (RFC-75).

### Pure `Version` & Level Catalog Operations

| Function | Signature | Semantics |
| :--- | :--- | :--- |
| `version-empty` | `(fn [i64] Version)` | Creates empty `Version` with `num-levels` (`>= 2`), `next-file-number = 2` |
| `version-edit-empty` | `(fn [] VersionEdit)` | Returns blank `VersionEdit` builder seed |
| `version-apply-edit` | `(fn [Version VersionEdit] (Result Version ManifestError))` | Purely applies deletions then additions, verifying non-overlap on `L1+` and monotonic counters |
| `version-find-l0-overlapping` | `(fn [Version bytes] (Vec FileMeta))` | Returns all L0 files whose `[min-key.user, max-key.user]` covers `user-key`, newest-first |
| `version-find-level-file` | `(fn [Version i64 bytes] (Option FileMeta))` | `O(log F)` lookup on `L1..Ln` via `fingertree-split` on `max-key.user >= user-key` |
| `version-level-size` | `(fn [Version i64] i64)` | `O(1)` total bytes in level `lvl` (`FingerTree` root measure for `L1+`) |
| `version-level-file-count` | `(fn [Version i64] i64)` | `O(1)` file count in level `lvl` |
| `version-live-files` | `(fn [Version] (HashMap i64 bool))` | Set of all referenced SST file numbers across every level |
| `version-to-snapshot-edit` | `(fn [Version] VersionEdit)` | Encodes complete `Version` state as a single baseline `VersionEdit` for rollover |

### Durable `MANIFEST` & `CURRENT` Operations

| Function | Signature | Semantics |
| :--- | :--- | :--- |
| `manifest-init` | `(fn [(StorageBackend s) s i64 i64] (tuple s (Result VersionSet ManifestError)))` | Creates `MANIFEST-000001` with empty snapshot edit, `sync`s, writes atomic `CURRENT` |
| `manifest-open` | `(fn [(StorageBackend s) s i64] (tuple s (Result VersionSet ManifestError)))` | Reads `CURRENT`, replays `MANIFEST-NNNNNN` via `wal-replay-records` (`RecoverTruncateTornTail`), folds edits, truncates torn tail, reopens `WalWriter` |
| `manifest-log-and-apply` | `(fn [(StorageBackend s) s VersionSet VersionEdit] (tuple s (Result VersionSet ManifestError)))` | Validates edit purely first, appends + `wal-sync`s to `MANIFEST`, rolls over if `>= manifest-max-bytes`, returns new `VersionSet` |
| `manifest-rollover` | `(fn [(StorageBackend s) s VersionSet] (tuple s (Result VersionSet ManifestError)))` | Writes snapshot edit to `MANIFEST-(N+1)`, `sync`s, atomically swaps `CURRENT`, unlinks old `MANIFEST-N` |
| `manifest-encode-edit` | `(fn [VersionEdit] bytes)` | Pure binary encoder for `VersionEdit` |
| `manifest-decode-edit` | `(fn [bytes] (Result VersionEdit ManifestError))` | Pure binary decoder rejecting unknown tags or truncated varints |

Internal helpers follow `manifest--*` and `version--*`: `manifest--format-name`, `version--measure-file`, `version--measure-combine`, `version--check-non-overlap`.

---

## 5. Crash-Safety & Pure-Functional Invariants

1. **Validate-Before-Write:** `manifest-log-and-apply` computes `(version-apply-edit cur edit)` purely in memory **before** writing a single byte to `MANIFEST`. Invariant violations (e.g., overlapping `L1+` key ranges, deleting an unknown file, or regressing `next-file-number`) fail cleanly without corrupting disk metadata.
2. **Atomic Manifest Rollover Protocol:**
   1. Allocate `new_num = cur.next-file-number`, write full `version-to-snapshot-edit` to `MANIFEST-<new_num>`, `wal-sync`, and close old writer.
   2. Atomically replace `CURRENT` via `storage-write-all-atomic("CURRENT.tmp", "CURRENT", "MANIFEST-<new_num>\n")`.
   3. Unlink old `MANIFEST-<old_num>`.
   - Crash before step 2 -> `CURRENT` still points to intact `MANIFEST-<old_num>`.
   - Crash after step 2 -> `CURRENT` points to complete `MANIFEST-<new_num>`.
3. **Torn-Tail Manifest Recovery:** A power failure mid-append to `MANIFEST-NNNNNN` leaves a torn WAL record at EOF; `manifest-open` cleanly stops at `valid-offset` (RFC-73), truncates the torn tail, and recovers the exact pre-crash `Version`—any newly flushed `.sst` from the uncommitted edit becomes an unreferenced orphan safely removed by startup GC.
4. **`L1..Ln` Non-Overlap Invariant:** For every consecutive pair `(f_i, f_{i+1})` in a `LevelSorted` `FingerTree`, `f_i.max-key < f_{i+1}.min-key` strictly, guaranteeing `version-find-level-file` inspects at most one SSTable per level `>= 1`.

---

## 6. Example Usage

```clojure
(defn commit-flush-to-l0 [backend st ^VersionSet vs ^FileMeta sst-meta ^i64 new-log-num]
  (let [edit (VersionEdit
               (Some new-log-num)
               (Some (+ (get sst-meta file-number) 1))
               (Some (get sst-meta max-seqno))
               (vec-push (vec-empty) (tuple 0 sst-meta))
               (vec-empty))]
    (manifest-log-and-apply backend st vs edit)))
```

---

## 7. Testing & Verification Plan

1. **Pure `Version` & `FingerTree` catalog tests (`tests/manifest_version.rs`):**
   - Apply 200 sequential `VersionEdit`s simulating L0 flushes and L1/L2 compactions; verify `version-find-level-file` matches linear scan on 1,000 probe keys and `version-level-size` matches summed byte sizes.
   - Verify invariant rejection: overlapping L1 key ranges, duplicate file numbers, deleting missing file, or regressing `last-seqno` all return `ManifestInvariantViolation`.
2. **Manifest persistence & rollover tests:**
   - Trigger rollover with a small `manifest-max-bytes = 256` across 20 edits; verify `CURRENT` advances, old `MANIFEST` is unlinked, and `manifest-open` restores identical `Version`.
3. **Exhaustive crash simulation (RFC-77 `MemFS`):**
   - Run `memfs-replay-all-crash-points` across `manifest-init`, multiple `manifest-log-and-apply` calls, and `manifest-rollover`, asserting `manifest-open` succeeds at **every single crash point** and recovers either the pre-edit or post-edit `Version` (never a corrupt or partial edit).
