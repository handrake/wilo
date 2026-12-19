# RFC-75: Immutable SSTable Format: Builder, Two-Level Index, Filter, and Footer (`std/sstable.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-59 (`docs/rfcs/rfc-59.md`), RFC-65 (`docs/rfcs/rfc-65.md`), RFC-66 (`docs/rfcs/rfc-66.md`), RFC-67 (`docs/rfcs/rfc-67.md`), RFC-68 (`docs/rfcs/rfc-68.md`), RFC-69 (`docs/rfcs/rfc-69.md`), RFC-72 (`docs/rfcs/rfc-72.md`), RFC-74 (`docs/rfcs/rfc-74.md`)
- **Target:** Complete immutable `.sst` file format with streaming builder, two-level partitioned index, Bloom/Ribbon filter block, range-tombstone meta block, properties block, 48-byte magic footer, and cached point/range readers

---

## 1. Summary

When a `MemTable` (RFC-65) fills up or LSM compaction merges levels, sorted `(InternalKey, bytes)` streams are materialized into immutable **Sorted String Table (`.sst`)** files. Once finalized and `fsync`ed, an `.sst` file is never modified—making it an ideal persistent data structure on disk that pairs naturally with Wilo's immutable WasmGC heap.

RFC-75 specifies `std/sstable.wilo`, defining Wilo's complete `.sst` binary layout, streaming builder, and cached reader:
- **Data Blocks:** RFC-74 prefix-compressed 4 KiB blocks holding sorted MVCC `(InternalKey, value)` entries.
- **Filter Block:** Full-table RFC-66 `BloomFilter` or RFC-67 `RibbonFilter` keyed on `user_key` to eliminate unnecessary disk I/O for negative lookups.
- **Range-Tombstone Meta Block (`"wilo.rangedel"`):** Serialized RFC-69 `RangeDelTable` covering `[start, end)` range deletes.
- **Two-Level Partitioned Index:** Top-level index pointing to fixed-size (~4 KiB) index partitions so opening large SSTables keeps memory bounded while supporting `O(log B)` block location.
- **Properties & Meta-Index Blocks + Fixed 48-Byte Magic Footer** with masked CRC32C.
- **Pure Cache Integration:** `sstable-get` and `sstable-cursor` thread both RFC-72 `(StorageBackend s)` state `s` and RFC-68's pure functional `(Cache (tuple i64 i64) Block)`.

### Goals
- Stream arbitrarily large sorted `(OrdCursor InternalKey bytes)` inputs to disk using bounded memory (flushing each 4 KiB data block as soon as it fills).
- Bound reader startup RAM via a two-level partitioned index (only the small top-level index, filter, and range tombstones stay pinned; index partitions and data blocks load on demand via RFC-68 `Cache`).
- Guarantee zero false negatives for MVCC point queries by hashing only `user_key` into the Bloom/Ribbon filter and honoring RFC-69 range tombstones at the requested `snapshot_seqno`.
- Run identically over WASI files (`s = unit`) and pure `MemFS` (`s = MemFS`, RFC-77).

### Non-Goals
- Partitioned filter blocks (single full-table Bloom/Ribbon filter suffices for 4–64 MiB SSTables; partitioned filters can be added under a new meta-index key later).
- Direct prefix-bloom extractors or multi-file merging iterators (the LSM level/DB merge layer composes `sstable-cursor` via RFC-59).

---

## 2. Motivation for Functional KV/LSM/MemTable

Immutable SSTables are the disk analogue of persistent trees:
- **Zero Read/Write Locking:** Because `.sst` files are write-once, readers hold an immutable `(SstableReader)` record and fetch blocks by `(file-id, block-offset)` without coordinating with compaction.
- **Pure Functional Block Cache:** Instead of mutating a global LRU cache inside `sstable-get`, threading RFC-68's pure `(Cache (tuple i64 i64) Block)` returns the updated cache alongside the lookup result—preserving referential transparency across the entire read path.
- **Space-Optimal Separators:** Computing the shortest separator `InternalKey` strictly between `prev_block.last_key` and `next_block.first_key` shrinks index partitions by 30–60% on long keys.

---

## 3. On-Disk Binary Layout & WasmGC Data Structures

### 3.1 Complete `.sst` File Layout (Offset `0` to `file_size`)

```text
+----------------------------------------------------------------------+
| Data Block 0          (RFC-74 framed block + 5 B trailer)            |
| Data Block 1          (RFC-74 framed block + 5 B trailer)            |
| ...                                                                  |
| Data Block D-1        (RFC-74 framed block + 5 B trailer)            |
+----------------------------------------------------------------------+
| Filter Block          ([tag: 1B || Bloom/Ribbon bytes] + 5 B trailer)|
+----------------------------------------------------------------------+
| RangeDel Meta Block   (RFC-74 block encoding RFC-69 RangeDelTable)   |
+----------------------------------------------------------------------+
| Index Partition 0     (RFC-74 block: sep_key -> BlockHandle)         |
| ...                                                                  |
| Index Partition P-1   (RFC-74 block: sep_key -> BlockHandle)         |
+----------------------------------------------------------------------+
| Top-Level Index Block (RFC-74 block: part_sep -> BlockHandle)        |
+----------------------------------------------------------------------+
| Properties Block      (RFC-74 block: prop_name -> varint/bytes)      |
+----------------------------------------------------------------------+
| Meta-Index Block      (RFC-74 block: meta_name -> BlockHandle)       |
+----------------------------------------------------------------------+
| Fixed 48-Byte Footer  (last 48 bytes of file)                        |
+----------------------------------------------------------------------+
```

- **`BlockHandle` encoding:** `(offset: uvarint, size: uvarint)` (RFC-55; at most 20 bytes total), where `size` is the exact on-disk byte length **including** the 5-byte block trailer.
- **Meta-Index Well-Known Keys (UTF-8 ASCII bytes):**
  - `"wilo.filter"` -> `BlockHandle` of Filter Block (omitted if `FilterNone`).
  - `"wilo.rangedel"` -> `BlockHandle` of Range-Tombstone Meta Block (omitted if empty).
  - `"wilo.properties"` -> `BlockHandle` of Properties Block.
- **Filter Block Payload:** Byte `0` is `1` (`BloomFilter`, RFC-66) or `2` (`RibbonFilter`, RFC-67), followed by the filter's serialized bytes, followed by the standard 5-byte RFC-74 compression/CRC32C trailer (`CompressNone`).
- **Fixed 48-Byte Footer:**

```text
+---------------------------+--------------------------+-------------------+--------------------+
| meta_index_handle (20 B)  | top_index_handle (16 B)  | magic (8 B BE)    | masked_crc32c (4 B)|
| offset 0..20 (zero-pad)   | offset 20..36 (zero-pad) | offset 36..44     | offset 44..48 (LE) |
+---------------------------+--------------------------+-------------------+--------------------+
```

  - **`magic`:** `0x57494C4F53535431` (`"WILOSST1"` in ASCII).
  - **`masked_crc32c`:** RFC-56 masked CRC32C computed over footer bytes `0..44`.

### 3.2 WasmGC Data Structures (`std/sstable.wilo`)

```clojure
(defrecord BlockHandle [^i64 offset ^i64 size])

(deftype FilterKind
  (FilterNone)
  (FilterBloom i64)        ;; bits per key (e.g. 10 -> ~1% FP rate)
  (FilterRibbon))          ;; compact RFC-67 Ribbon filter for L2+

(deftype TableFilter
  (TableFilterNone)
  (TableFilterBloom BloomFilter)
  (TableFilterRibbon RibbonFilter))

(defrecord SstableOptions
  [^BlockConfig data-block-config
   ^i64 index-partition-size   ;; default 4096 bytes per index partition
   ^FilterKind filter-kind
   ^bool verify-checksums])

(defrecord SstableProperties
  [^i64 entry-count
   ^i64 raw-key-bytes
   ^i64 raw-value-bytes
   ^i64 data-block-count
   ^i64 min-seqno
   ^i64 max-seqno
   ^bool has-range-del
   ^str filter-name])

(defrecord SstableBuildMeta
  [^i64 file-size
   ^InternalKey min-key
   ^InternalKey max-key
   ^SstableProperties props])

(defrecord SstableReader
  [^i64 file-id
   ^str path
   ^i64 file-size
   ^Block top-index
   ^TableFilter filter
   ^(Option RangeDelTable) range-dels
   ^SstableProperties props
   ^bool verify-checksums])

(deftype SstableLookup
  (SstFound bytes)         ;; Value found at highest seqno <= snapshot
  (SstDeleted)             ;; Point tombstone or RangeDel tombstone covers key
  (SstNotFound))           ;; Key absent in this SSTable

(deftype SstableError
  (SstIo StorageError)
  (SstBlock BlockError)
  (SstBadMagic i64)
  (SstBadFooter str)
  (SstUnsortedKeys str)
  (SstEmptyTable))
```

---

## 4. Complete Public API & Type Signatures (`std/sstable.wilo`)

Requires `std/option.wilo`, `std/result.wilo`, `std/vec.wilo`, `std/stream.wilo` (RFC-59), `std/memtable.wilo` (RFC-65), `std/bloom.wilo` (RFC-66), `std/ribbon.wilo` (RFC-67), `std/cache.wilo` (RFC-68), `std/range_tombstone.wilo` (RFC-69), `std/storage.wilo` (RFC-72), and `std/sstable_block.wilo` (RFC-74).

| Function | Signature | Semantics |
| :--- | :--- | :--- |
| `sstable-options-default` | `(fn [] SstableOptions)` | 4 KiB data blocks, 4 KiB index partitions, `(FilterBloom 10)`, `verify-checksums = true` |
| `sstable-build` | `(fn [(StorageBackend s) s str SstableOptions (OrdCursor InternalKey bytes) (Option RangeDelTable)] (tuple s (Result SstableBuildMeta SstableError)))` | Streams sorted entries to `path.tmp`, writes meta/index/footer, `sync`s, renames to `path`, `sync-dir`s; returns `SstableBuildMeta` |
| `sstable-open` | `(fn [(StorageBackend s) s i64 str bool] (tuple s (Result SstableReader SstableError)))` | Reads 48-byte footer, validates magic + CRC32C, loads `Meta-Index`, `Properties`, `Top-Index`, `Filter`, and `RangeDelTable` |
| `sstable-get` | `(fn [(StorageBackend s) s SstableReader (Cache (tuple i64 i64) Block) bytes i64] (tuple s (Cache (tuple i64 i64) Block) (Result SstableLookup SstableError)))` | MVCC point lookup for `(user-key, snapshot-seqno)` using filter, range tombstones, two-level index, and pure block cache |
| `sstable-scan-range` | `(fn [(StorageBackend s) s SstableReader (Cache (tuple i64 i64) Block) (Option InternalKey) (Option InternalKey)] (tuple s (Cache (tuple i64 i64) Block) (Result (Vec (tuple InternalKey bytes)) SstableError)))` | Reads sorted entries in `[start, end)` across partitions/blocks, populating the cache |
| `sstable-cursor-open` | `(fn [(StorageBackend s) s SstableReader (Cache (tuple i64 i64) Block) (Option InternalKey)] (tuple s (Cache (tuple i64 i64) Block) (Result SstableCursor SstableError)))` | Opens a lazy two-level cursor positioned at `>= seek-key` (or start of table) |
| `sstable-cursor-next` | `(fn [(StorageBackend s) s SstableReader (Cache (tuple i64 i64) Block) SstableCursor] (tuple s (Cache (tuple i64 i64) Block) (Result (Option (tuple (tuple InternalKey bytes) SstableCursor)) SstableError)))` | Lazily yields next `(InternalKey, bytes)` and advances across data blocks and index partitions on demand |

Internal helpers follow `sstable--*`: `sstable--encode-handle`, `sstable--decode-handle`, `sstable--encode-footer`, `sstable--decode-footer`, `sstable--read-block-cached`, `sstable--shortest-separator`.

---

## 5. Crash-Safety & Pure-Functional Invariants

1. **Atomic File Publication:** `sstable-build` writes exclusively to `<path>.tmp`, calls `storage-sync`, closes the handle, renames `<path>.tmp` to `<path>`, and calls `storage-sync-dir`. A crash at any earlier point leaves either no `.sst` or an unreferenced `.tmp` file that startup GC deletes safely.
2. **Lookup Precedence (MVCC + Range Tombstone Correctness):**
   In `sstable-get(reader, cache, user_key, snapshot_seqno)`:
   1. Query `reader.filter` with `user_key`; if negative, check `reader.range-dels` (a range tombstone can cover a key that has no point entry in the table!) before returning `SstNotFound` or `SstDeleted`.
   2. Otherwise, look up `(user_key, snapshot_seqno, ValueKindMax)` in `top-index` -> cached index partition -> cached data block using `internal-key-cmp` (RFC-65).
   3. Let `point_seq` be the sequence number of the matching point entry (if any) and `del_seq` be the max covering range-tombstone sequence number `<= snapshot_seqno` from `reader.range-dels`. If `del_seq > point_seq`, return `SstDeleted`; else return `SstFound val` (for `Put`) or `SstDeleted` (for `Delete`).
3. **Strict Monotonicity Check:** `sstable-build` rejects any out-of-order key from the input `OrdCursor` with `(Err (SstUnsortedKeys ...))`, preventing silent binary-search corruption.
4. **Block Cache Key Uniqueness:** Every SSTable receives a monotonically increasing `file-id` from RFC-76's `VersionSet`, guaranteeing `(tuple file-id block-offset)` never collides across compactions.

---

## 6. Example Usage

```clojure
(defn build-and-query-sst [backend st ^OrdCursor cursor ^Cache cache]
  (let [opts (sstable-options-default)]
    (match (sstable-build backend st "000042.sst" opts cursor (None))
      [(tuple st1 (Err e)) (tuple st1 cache (Err e))]
      [(tuple st1 (Ok _meta))
       (match (sstable-open backend st1 42 "000042.sst" true)
         [(tuple st2 (Err e)) (tuple st2 cache (Err e))]
         [(tuple st2 (Ok reader))
          (sstable-get backend st2 reader cache (bytes-from-str "user:0002") 100)])])))
```

---

## 7. Testing & Verification Plan

1. **End-to-end builder & reader tests (`tests/sstable.rs`, running on both WASI and RFC-77 `MemFS`):**
   - Build tables with 1, 100, and 10,000 keys spanning multiple index partitions (verifying two-level index navigation and shortest separators).
   - Test both `FilterBloom` (RFC-66) and `FilterRibbon` (RFC-67): verify 0% false negatives across all present keys and < 2% false positives across 5,000 absent keys.
   - Verify MVCC shadowing (multiple versions of the same `user_key` at seqnos `10`, `25`, `40`) and interaction with RFC-69 `RangeDelTable` tombstones at seqnos `15` and `50`.
   - Verify cache hit accounting: second `sstable-get` on the same key performs zero `storage-pread` calls.
2. **Corruption detection tests:**
   - Corrupt footer magic -> `SstBadMagic`; corrupt footer CRC -> `SstBadFooter`; corrupt data block byte -> `SstBlock (BlockCorruptChecksum ...)`.
   - Unsorted input cursor -> `SstUnsortedKeys`.
