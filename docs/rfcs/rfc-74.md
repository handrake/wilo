# RFC-74: Prefix-Compressed SSTable Data Blocks and Restart-Point Binary Search (`std/sstable_block.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-8 (`docs/rfcs/rfc-8.md`), RFC-54 (`docs/rfcs/rfc-54.md`), RFC-55 (`docs/rfcs/rfc-55.md`), RFC-56 (`docs/rfcs/rfc-56.md`), RFC-57 (`docs/rfcs/rfc-57.md`), RFC-59 (`docs/rfcs/rfc-59.md`)
- **Target:** Immutable 4 KiB prefix-compressed SSTable block format with periodic full-key restart points, binary search over immutable `bytes`, optional compression + CRC32C trailer, and zero-copy `BytesView` cursors

---

## 1. Summary

An SSTable (RFC-75) is composed of immutable, self-contained **blocks**—data blocks, index partitions, top-level index blocks, meta-index blocks, and properties blocks. Because keys inside a block are strictly sorted, adjacent keys typically share long prefixes (e.g., table prefixes, tenant IDs, timestamps, or identical `user_key`s with descending MVCC sequence numbers).

RFC-74 defines `std/sstable_block.wilo`, implementing LevelDB/RocksDB's **prefix-compressed block format**:
- Each entry encodes `(shared_len, unshared_len, value_len, key_delta, value)` using RFC-55 unsigned varints.
- Every `R = 16` entries, a **restart point** resets `shared_len = 0` and stores the full key, recording its byte offset in a fixed-width `u32` LE array at the end of the block.
- On disk, each block carries a 5-byte trailer: 1-byte RFC-57 compression tag + 4-byte RFC-56 masked CRC32C checksum.
- Decoding validates checksum and bounds once, yielding an immutable `(Block)` value that supports **direct binary search over restart points** and **zero-copy `BytesView` value access** without deserializing entries into heap collections.

### Goals
- Achieve high space efficiency on sorted keys via prefix delta encoding and optional LZ4/Snappy compression (RFC-57).
- Support `O(log(N / R) + R)` point lookups directly on immutable WasmGC `bytes` with zero heap-map materialization.
- Support both default unsigned-lexicographic `bytes` ordering and custom key comparators (required for RFC-65 `InternalKey` `user_key ASC, seqno DESC` ordering in RFC-75).
- Provide purely functional immutable `BlockCursor` snapshots and an RFC-59 `OrdCursor` adapter.

### Non-Goals
- Hash-index acceleration inside data blocks (RocksDB `kDataBlockBinaryAndHash`; future optimization).
- Mutable in-place block editing (SSTable blocks are strictly write-once).
- Multi-block iteration or file I/O (belongs in RFC-75 `std/sstable.wilo`).

---

## 2. Motivation for Functional KV/LSM/MemTable

In a WasmGC runtime, deserializing a 4 KiB block of 150 entries into a `Vec` of `(bytes, bytes)` tuples allocates hundreds of short-lived GC structs on every cache miss or scan. By storing a cached `(Block)` simply as its immutable uncompressed `bytes` buffer plus two `i64` footer indices (`restarts-offset`, `num-restarts`):
- **Cache footprint is minimal:** RFC-68's pure `Cache` holds one flat `(array (mut i8))` per 4 KiB block.
- **Reads are zero-copy for values:** Each value is returned as an RFC-54 `BytesView` pointing directly into `block.data` (`(offset, len)`).
- **Cursors are persistent values:** `BlockCursor` is a tiny immutable record; advancing returns a new `BlockCursor` without mutating prior snapshots.

---

## 3. On-Disk Binary Layout & WasmGC Data Structures

### 3.1 Uncompressed Block Payload Format
Default target size is `4,096` bytes (`BLOCK_DEFAULT_SIZE = 4096`) and restart interval `R = 16` (`BLOCK_DEFAULT_RESTART_INTERVAL = 16`).

```text
+----------------------------------------------------------------------+
| Entry 0 (restart 0: shared = 0, full key)                            |
| Entry 1 (shared >= 0, key delta from Entry 0)                        |
| ...                                                                  |
| Entry 15                                                             |
| Entry 16 (restart 1: shared = 0, full key)                           |
| ...                                                                  |
+----------------------------------------------------------------------+
| Restart Offsets Array: num_restarts * 4 bytes (each u32 LE offset)   |
+----------------------------------------------------------------------+
| num_restarts: 4 bytes (u32 LE)                                       |
+----------------------------------------------------------------------+

Entry Encoding:
  shared_bytes   : uvarint (RFC-55)   ; always 0 at restart points
  unshared_bytes : uvarint (RFC-55)
  value_len      : uvarint (RFC-55)
  key_delta      : [u8; unshared_bytes]
  value          : [u8; value_len]
```

### 3.2 On-Disk Framed Block Trailer (5 Bytes)
When written to an SSTable file, the payload (either raw or compressed via RFC-57) is followed by a 5-byte trailer:

```text
+------------------------------------+------------------+---------------------+
| Payload (raw or compressed bytes)  | codec_tag (1 B)  | masked_crc32c (4 B) |
+------------------------------------+------------------+---------------------+
```

- **`codec_tag`:** `0 = CompressNone`, `1 = CompressLz4`, `2 = CompressSnappy` (RFC-57).
- **`masked_crc32c` (`i32` LE):** RFC-56 CRC32C over `[payload || codec_tag]`, masked identically to RFC-73.

### 3.3 WasmGC Data Structures (`std/sstable_block.wilo`)

```clojure
(deftype BlockError
  (BlockCorruptChecksum i32 i32)    ;; (expected, actual)
  (BlockCorruptTrailer str)
  (BlockCorruptEntry i64 str)       ;; (byte-offset, detail)
  (BlockDecompressFailed str))

(defrecord BlockConfig
  [^i64 target-block-size           ;; default 4096
   ^i64 restart-interval            ;; default 16 (must be >= 1)
   ^CompressionCodec codec])        ;; RFC-57 codec

;; Single-use linear builder backed by RFC-8 bytes-builder (freezes on finish)
(defrecord BlockBuilder
  [^BlockConfig config
   ^bytes-builder buf
   ^bytes last-key
   ^(Vec i64) restarts
   ^i64 since-restart
   ^i64 entry-count])

;; Immutable decoded block (safe to share across RFC-68 Cache and cursors)
(defrecord Block
  [^bytes data
   ^i64 restarts-offset             ;; byte offset where restart array begins
   ^i64 num-restarts])

;; Immutable cursor snapshot inside a Block
(defrecord BlockCursor
  [^Block block
   ^i64 offset                      ;; byte offset of current entry
   ^i64 next-offset                 ;; byte offset of following entry
   ^i64 restart-idx
   ^bytes current-key
   ^BytesView current-val
   ^bool valid])
```

---

## 4. Complete Public API & Type Signatures (`std/sstable_block.wilo`)

Requires `std/option.wilo`, `std/result.wilo`, `std/vec.wilo`, `std/bytes_view.wilo` (RFC-54), `std/encoding.wilo` (RFC-55), `std/checksum.wilo` (RFC-56), `std/compress.wilo` (RFC-57), and `std/stream.wilo` (RFC-59).

### Builder & Encoding

| Function | Signature | Semantics |
| :--- | :--- | :--- |
| `sstable-block-config-default` | `(fn [] BlockConfig)` | `target = 4096`, `restart-interval = 16`, `codec = CompressNone` |
| `sstable-block-builder-new` | `(fn [BlockConfig] BlockBuilder)` | Allocates fresh `bytes-builder` pre-sized to `target-block-size` |
| `sstable-block-builder-add` | `(fn [BlockBuilder bytes bytes] BlockBuilder)` | Appends `(key, val)`; computes shared prefix with `last-key` or starts a restart point |
| `sstable-block-builder-estimated-size` | `(fn [BlockBuilder] i64)` | Current payload bytes + `(num_restarts + 1) * 4` |
| `sstable-block-builder-empty?` | `(fn [BlockBuilder] bool)` | `true` iff `entry-count == 0` |
| `sstable-block-builder-finish` | `(fn [BlockBuilder] (tuple bytes bytes))` | Writes restart array + count, freezes `bytes-builder`, compresses if configured, appends 5-byte trailer; returns `(tuple framed-bytes last-key)` |
| `sstable-block-decode` | `(fn [bytes bool] (Result Block BlockError))` | Optionally verifies masked CRC32C, decompresses payload, validates restart array monotonicity & bounds |

### Binary Search & Pure Cursor Navigation

| Function | Signature | Semantics |
| :--- | :--- | :--- |
| `sstable-block-cursor` | `(fn [Block] BlockCursor)` | Returns cursor at entry `0` (or invalid cursor if empty) |
| `sstable-block-seek` | `(fn [Block bytes] BlockCursor)` | Seeks to first entry with `key >= target` under unsigned `bytes` order |
| `sstable-block-seek-by` | `(fn [Block bytes (fn [bytes bytes] i32)] BlockCursor)` | Seeks using custom comparator (`<0`, `0`, `>0`) for `InternalKey` ordering |
| `sstable-block-get` | `(fn [Block bytes] (Option BytesView))` | Exact-match point lookup returning zero-copy `BytesView` |
| `sstable-block-cursor-valid?` | `(fn [BlockCursor] bool)` | Returns `true` if cursor points to a valid entry |
| `sstable-block-cursor-key` | `(fn [BlockCursor] bytes)` | Reconstructed full key at current position |
| `sstable-block-cursor-val` | `(fn [BlockCursor] BytesView)` | Zero-copy `BytesView` of value at current position |
| `sstable-block-cursor-next` | `(fn [BlockCursor] BlockCursor)` | Purely advances to next entry, reconstructing next key from `current-key` prefix + delta |
| `sstable-block-to-ord-cursor` | `(fn [Block] (OrdCursor bytes BytesView))` | Adapts `Block` into an RFC-59 generic `OrdCursor` |

Internal helpers follow `sstable-block--*`: `sstable-block--shared-prefix-len`, `sstable-block--restart-offset`, `sstable-block--read-restart-key`, `sstable-block--decode-entry`, `sstable-block--bsearch-restarts`.

---

## 5. Crash-Safety & Pure-Functional Invariants

1. **Restart-Point Binary Search Algorithm (`sstable-block--bsearch-restarts`):**
   - Binary search `lo = 0`, `hi = num_restarts - 1` reading full keys at `restart_offset(mid)` (where `shared == 0`, so key is a direct slice with zero reconstruction).
   - Find the largest restart index `r` whose key is `< target` (or `0` if `target <= restart[0]`).
   - Linearly scan forward from `restart_offset(r)` at most `R` entries until `entry_key >= target` or `offset == restarts-offset`.
2. **Strict Decode Validation:** `sstable-block-decode` rejects payloads `< 5` bytes (trailer), payloads `< 4` bytes uncompressed (restart count), `num_restarts * 4 + 4 > payload_len`, or out-of-bounds restart offsets—returning `(Err (BlockCorrupt...))` rather than trapping on corrupted disk blocks.
3. **Freeze-on-Exit Safety (RFC-8):** `sstable-block-builder-finish` calls `bytes-builder-freeze` once. Any accidental reuse of the consumed `BlockBuilder` traps deterministically via RFC-8's post-freeze guard, guaranteeing the resulting `Block.data` is unaliased and strictly immutable.
4. **Compression Fallback:** If compression (`LZ4` or `Snappy`) fails to shrink the block below `87.5%` of uncompressed size (`compressed_len >= raw_len - (raw_len / 8)`), `sstable-block-builder-finish` stores the raw payload with `codec_tag = CompressNone` to avoid paying decompression CPU for incompressible data.

---

## 6. Example Usage

```clojure
(defn block-roundtrip-demo []
  (let [b0 (sstable-block-builder-new (sstable-block-config-default))
        b1 (sstable-block-builder-add b0 (bytes-from-str "user:0001") (bytes-from-str "alice"))
        b2 (sstable-block-builder-add b1 (bytes-from-str "user:0002") (bytes-from-str "bob"))
        b3 (sstable-block-builder-add b2 (bytes-from-str "user:0005") (bytes-from-str "eve"))]
    (match (sstable-block-builder-finish b3)
      [(tuple on-disk _last-key)
       (match (sstable-block-decode on-disk true)
         [(Err e) (Err e)]
         [(Ok blk)
          (let [cur (sstable-block-seek blk (bytes-from-str "user:0002"))]
            (Ok (tuple (sstable-block-cursor-key cur)
                       (bytes-view-to-bytes (sstable-block-cursor-val cur)))))])])))
```

---

## 7. Testing & Verification Plan

1. **Block encoding & search tests (`tests/sstable_block.rs`):**
   - Empty block, 1-entry block, exact restart boundary (`16`, `32`, `64` entries), and > 4 KiB large values.
   - Seek before first key, exact match at restart points, exact match mid-restart interval, seek between keys, and seek past last key (returns invalid cursor).
   - Full forward scan via `sstable-block-cursor-next` matches original `(key, val)` pairs byte-for-byte.
   - Custom comparator seek (`sstable-block-seek-by`) tested with `InternalKey` (`user_key ASC, seqno DESC`) ordering.
2. **Compression & checksum tests:**
   - Round-trip with `CompressNone`, `CompressLz4`, and `CompressSnappy` (RFC-57), plus incompressible random data triggering automatic fallback to `CompressNone`.
   - Bit-flip in payload, codec byte, or CRC trailer returns `BlockCorruptChecksum`; truncated or invalid restart count returns `BlockCorruptTrailer`.
3. **Persistence invariant check:** Verify cloning a `BlockCursor` mid-scan and advancing one copy leaves the earlier snapshot's key/value completely unchanged.
