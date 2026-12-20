# RFC-80: Immutable Value-Log (WiscKey / BlobDB) Separation and Pure Blob GC (`std/vlog.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-54 (`docs/rfcs/rfc-54.md`), RFC-56 (`docs/rfcs/rfc-56.md`), RFC-57 (`docs/rfcs/rfc-57.md`), RFC-72 (`docs/rfcs/rfc-72.md`), RFC-75 (`docs/rfcs/rfc-75.md`), RFC-76 (`docs/rfcs/rfc-76.md`), RFC-79 (`docs/rfcs/rfc-79.md`)
- **Target:** Pure-Wilo key-value separation (`.blob` files), 24-byte `BlobRef` SSTable pointers, and streaming Blob GC in `std/vlog.wilo` (zero compiler changes)

---

## 1. Summary

Standard LSM-trees store keys and values inline inside every SSTable. When values are large (e.g., 4 KiB–1 MiB JSON documents, images, embeddings, or serialized blobs), leveled compaction repeatedly reads, decompresses, and rewrites those large values across `L0 → L1 → ... → L6`, causing `10x–40x` write amplification and polluting WasmGC block caches with oversized data blocks.

RFC-80 introduces **`std/vlog.wilo`**, an immutable **WiscKey / RocksDB BlobDB-style Value-Log** integrated cleanly into Wilo's functional storage stack:
1. During MemTable flush (RFC-81) or compaction (RFC-79), values with `(bytes-len val) >= min_blob_size` are appended to immutable `.blob` files (framed with CRC32C from RFC-56 and optional LZ4/Snappy compression from RFC-57).
2. The SSTable stores only a compact **24-byte `BlobRef`** pointer `(file_id, offset, len, crc32c)` tagged with `ValueKind::BlobPtr` (RFC-65).
3. `Version` (RFC-76) tracks immutable `BlobFileMeta` records including live vs. garbage byte counters.
4. **Pure streaming Blob GC** rewrites only live records from high-garbage `.blob` files into fresh `.blob` files and emits a `VersionEdit`, reclaiming space safely without breaking active snapshots.

### Goals
- Cut LSM compaction write amplification by an order of magnitude for large-value workloads while keeping SSTable data blocks small, cache-friendly, and fast to scan on WasmGC.
- Keep `.blob` files strictly **immutable once sealed**, matching Wilo's append-only crash safety and snapshot semantics.
- Store self-describing records (`key`, `seqno`, `value`, `crc32c`) inside `.blob` files so Blob GC can verify liveness against the LSM tree without maintaining a separate mutable back-index.
- Provide `O(1)` positioned reads (`pread`) via RFC-72 `(StorageBackend s)` with end-to-end CRC32C verification.
- Zero compiler changes: pure Wilo using `bytes`, `bytes-builder`, `BytesView`, RFC-56 checksums, and RFC-57 compression.

### Non-Goals
- Direct WAL-as-VLog without flush separation (flushing from `MemTable` to `.blob` keeps WAL recovery simple and avoids long-lived WAL retention).
- Unordered in-place blob compaction or mutable free-space bitmaps inside `.blob` files.
- Streaming partial-slice reads of multi-gigabyte blobs (each blob record fits in a WasmGC `bytes` array).

---

## 2. Motivation for Functional Value-Log Separation

On WasmGC, every SSTable data block decoded into the pure RFC-68 `Cache` is a heap-allocated `bytes` array. Mixing 16-byte keys with 64 KiB values inside SSTables causes two severe penalties:
1. **Compaction amplification:** Re-sorting 100 MiB of keys drags 10 GiB of unchanged large values through `KMergeCursor` and `SstBuilder` at every level.
2. **Cache thrashing:** A 4 KiB block cache entry holds only a fraction of a key-value pair instead of hundreds of sorted keys, collapsing index locality during range scans.

With immutable `.blob` files:
- SSTables stay tiny (holding only keys + 24-byte `BlobRef`s), so L0–Ln compactions stay fast and metadata-heavy.
- Point reads pay one extra positioned `pread` only for the single winning key (never for shadowed versions or Bloom-filtered misses).
- Pure functional GC simply streams an old `.blob` file, checks liveness against an immutable `Version` + active snapshot set, writes surviving records to a new `.blob` file, and commits a `VersionEdit`.

---

## 3. Data Representation & On-Disk Binary Format

### 3.1 `BlobRef` (24-Byte Fixed Pointer Stored in SSTable)

```clojure
(defrecord BlobRef
  [^i64 file_id   ;; 8 bytes LE: identifies `<file_id>.blob`
   ^i64 offset    ;; 8 bytes LE: byte offset of BlobRecord frame in `.blob`
   ^i32 len       ;; 4 bytes LE: total frame byte length on disk
   ^i32 crc32c])  ;; 4 bytes LE: CRC32C of frame payload (matches on-disk record)
```

Binary layout (`24` bytes, little-endian): `[file_id: i64][offset: i64][len: i32][crc32c: i32]`.

### 3.2 `.blob` File Layout

```text
+---------------------------------------------------------------+
| Header (32 bytes):                                            |
|   magic      : 8 bytes  ("WILOBLOB")                          |
|   version    : 4 bytes  (u32 LE = 1)                          |
|   codec      : 4 bytes  (0=None, 1=LZ4, 2=Snappy)             |
|   file_id    : 8 bytes  (i64 LE)                              |
|   flags      : 4 bytes  (reserved = 0)                        |
|   header_crc : 4 bytes  (CRC32C of bytes 0..28)               |
+---------------------------------------------------------------+
| Record 0 .. Record N-1:                                       |
|   key_len    : 4 bytes  (i32 LE)                              |
|   raw_vlen   : 4 bytes  (i32 LE, uncompressed value length)   |
|   disk_vlen  : 4 bytes  (i32 LE, stored value length)         |
|   seqno      : 8 bytes  (i64 LE, MVCC sequence number)        |
|   key_bytes  : key_len bytes                                  |
|   val_bytes  : disk_vlen bytes (compressed per header codec)  |
|   record_crc : 4 bytes  (CRC32C over key_len..val_bytes)      |
+---------------------------------------------------------------+
| Footer (32 bytes):                                            |
|   record_cnt : 8 bytes  (i64 LE)                              |
|   min_seqno  : 8 bytes  (i64 LE)                              |
|   max_seqno  : 8 bytes  (i64 LE)                              |
|   footer_crc : 4 bytes  (CRC32C of footer fields)             |
|   magic      : 4 bytes  ("BLBE")                              |
+---------------------------------------------------------------+
```

### 3.3 Configuration, Metadata & GC Types

```clojure
(defrecord BlobConfig
  [^bool enabled
   ^i64 min_blob_size            ;; e.g. 4096 bytes
   ^i64 target_blob_file_size    ;; e.g. 67108864 (64 MiB)
   ^CompressionCodec compression
   ^f64 gc_discardable_ratio])   ;; e.g. 0.50 (GC when >= 50% garbage)

(defrecord BlobFileMeta
  [^i64 file_id
   ^i64 total_bytes
   ^i64 total_records
   ^i64 garbage_bytes
   ^i64 garbage_records
   ^i64 min_seqno
   ^i64 max_seqno
   ^CompressionCodec codec])

(defrecord BlobWriter
  [^i64 file_id
   ^FileHandle handle
   ^i64 offset
   ^i64 record_count
   ^i64 min_seqno
   ^i64 max_seqno
   ^CompressionCodec codec])

(defrecord BlobGcJob
  [^(Vec BlobFileMeta) input_blobs
   ^i64 min_snapshot_seqno])

(defrecord BlobGcResult
  [^VersionEdit edit
   ^(Vec i64) obsolete_blob_ids
   ^i64 next_file_id
   ^i64 records_rewritten
   ^i64 bytes_reclaimed])

(deftype BlobError
  (BlobIo IoError)
  (BlobBadMagic str)
  (BlobCorruptCrc i64 i64)
  (BlobDecompressErr str)
  (BlobNotFound i64))
```

---

## 4. Public API & Type Signatures

Module: `std/vlog.wilo` (internal helpers use `vlog--*`; all records destructured via `match`).

| Function | Polymorphic Type | Semantics |
| :--- | :--- | :--- |
| `blob-config-default` | `(fn [] BlobConfig)` | Default config (`enabled = false`, `min_blob_size = 4096`, `target = 64 MiB`, `Lz4`, `gc_ratio = 0.5`) |
| `vlog-should-separate?` | `(fn [BlobConfig bytes] bool)` | Pure check: `enabled && (bytes-len val) >= min_blob_size` |
| `blob-ref-encode` | `(fn [BlobRef] bytes)` | Encodes `BlobRef` into exact 24-byte immutable `bytes` |
| `blob-ref-decode` | `(fn [BytesView] (Result BlobRef BlobError))` | Zero-copy decodes a 24-byte `BytesView` into `BlobRef` |
| `vlog-writer-open` | `forall s. (fn [(StorageBackend s) s i64 CompressionCodec] (Result (tuple BlobWriter s) BlobError))` | Creates `<file_id>.blob` and writes verified 32-byte header |
| `vlog-append` | `forall s. (fn [(StorageBackend s) s BlobWriter bytes bytes i64] (Result (tuple (tuple BlobRef BlobWriter) s) BlobError))` | Compresses (if configured), checksums, appends record, returns `(BlobRef, new_writer)` |
| `vlog-writer-finish` | `forall s. (fn [(StorageBackend s) s BlobWriter] (Result (tuple BlobFileMeta s) BlobError))` | Writes 32-byte footer, calls `storage-sync`, closes file, returns `BlobFileMeta` |
| `vlog-read` | `forall s. (fn [(StorageBackend s) s BlobRef CompressionCodec] (Result (tuple bytes s) BlobError))` | Positioned `pread` of `ref.len` at `ref.offset`, verifies CRC32C against `ref.crc32c`, decompresses |
| `vlog-plan-gc` | `(fn [Version BlobConfig i64] (Option BlobGcJob))` | `^pure`: picks `.blob` files with `garbage_bytes / total_bytes >= gc_discardable_ratio` |
| `vlog-run-gc` | `forall s. (fn [(StorageBackend s) s BlobGcJob (fn [bytes i64 BlobRef s] (Result (tuple bool s) BlobError)) i64 BlobConfig] (Result (tuple BlobGcResult s) BlobError))` | Streams `input_blobs`, calls liveness oracle `(key, seqno, old_ref, s) -> live?`, rewrites live blobs to new `.blob` + emits `VersionEdit` |

---

## 5. Correctness, Complexity & Pure-Functional Invariants

1. **End-to-end integrity:** Every `BlobRef` embeds the record's `crc32c`; `vlog-read` validates both the on-disk frame checksum and equality with `ref.crc32c`, catching both torn writes and silent pointer corruption.
2. **Garbage accounting accuracy:** During RFC-79 compaction, whenever a `ValueKind::BlobPtr` record is dropped, compaction increments `garbage_bytes` and `garbage_records` for `ref.file_id` inside `VersionEdit`. `Version` therefore tracks exact discardable ratios with zero background scanning.
3. **Snapshot-safe Blob GC:** `vlog-run-gc` treats a blob record `(key, seqno, old_ref)` as live if **either** (a) the current LSM head for `key` still points to `old_ref`, **or** (b) `seqno` is visible to any active MVCC snapshot stripe. Old `.blob` files are never unlinked directly by `vlog-run-gc`; they flow through RFC-79's `gc-live-files` + `gc-sweep-obsolete` after `MANIFEST` commits.
4. **Rewritten pointer atomicity:** For every live record relocated from `old_ref` to `new_ref`, `vlog-run-gc` emits a corresponding `BlobPtr` rewrite batch (preserving the original `seqno` or writing a fresh non-conflicting pointer update) committed atomically alongside the new `BlobFileMeta` in `VersionEdit`.
5. **Complexity:** Point read dereference is `O(1)` positioned `pread` (`1` I/O); `vlog-append` is `O(|k| + |v|)` sequential append; `vlog-run-gc` streams in `O(1)` WasmGC memory per record.

---

## 6. Example Usage

```clojure
;; Flushing a large value into a .blob file and reading it back via BlobRef
(defn write-and-read-blob [backend fs0 file-id key val seqno]
  (result-and-then
    (fn [p1]
      (match p1
        [(tuple w0 fs1)
         (result-and-then
           (fn [p2]
             (match p2
               [(tuple (tuple bref w1) fs2)
                (result-and-then
                  (fn [p3]
                    (match p3
                      [(tuple meta fs3)
                       (vlog-read backend fs3 bref (Lz4))]))
                  (vlog-writer-finish backend fs2 w1))]))
           (vlog-append backend fs1 w0 key val seqno))]))
    (vlog-writer-open backend fs0 file-id (Lz4))))
```

---

## 7. Testing & Verification Plan

1. **Binary framing & `BlobRef` round-trip:** Encode/decode `BlobRef` edge values (`file_id = 0, i64::MAX`, large offsets, high-bit `crc32c`), asserting exact 24-byte length.
2. **Compression & corruption detection:** Write records under `NoCompression`, `Lz4`, and `Snappy`; flip single bytes in header, key, compressed payload, and footer via RFC-77 `MemFS`, asserting `BlobBadMagic` / `BlobCorruptCrc`.
3. **Threshold routing:** Verify values `< min_blob_size` remain inline while values `>= min_blob_size` produce `BlobRef` pointers.
4. **Blob GC liveness & snapshot safety:** Populate 100 large values across 2 `.blob` files, overwrite 70 of them, pin a snapshot before the overwrite, run `vlog-plan-gc` and `vlog-run-gc`; verify snapshot reads still succeed, release snapshot, re-run GC, and verify 70% space reclamation.
5. **Write-amplification benchmark:** Compare total bytes written across 10,000 updates of 16 KiB values with `BlobConfig.enabled = false` vs `true` on `MemFS` I/O counters, verifying >4x reduction in compaction bytes written.
