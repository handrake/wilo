# RFC-57: Pure Functional Block Compression (`std/compress.wilo`: LZ4 Block and Snappy)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-5 (`docs/rfcs/rfc-5.md`), RFC-7 (`docs/rfcs/rfc-7.md`), RFC-8 (`docs/rfcs/rfc-8.md`), RFC-54 (`docs/rfcs/rfc-54.md`), RFC-55 (`docs/rfcs/rfc-55.md`)
- **Target:** Pure-Wilo `std/compress.wilo` (zero compiler changes)

---

## 1. Summary

Sorted SSTable data blocks (typically 4 KiB–64 KiB) and batched WAL payloads contain heavy key/value repetition that compresses 2x–5x with fast LZ77-family block codecs. Because Wilo maintains a zero-dependency Rust compiler and compiles directly to standalone WasmGC without linking C libraries (`liblz4`, `libsnappy`), compression belongs in the pure-Wilo standard library.

RFC-57 specifies `std/compress.wilo`, implementing **LZ4 Raw Block** and **Snappy Raw Block** compression and decompression in pure Wilo over `BytesView` (RFC-54), `bytes-builder` (RFC-8), and `uvarint` (RFC-55):

1. **LZ4 Block Codec:** Compatible with the official LZ4 block format (`lz4-compress`, `lz4-decompress`), plus size-prefixed framing (`lz4-compress-framed`, `lz4-decompress-framed`) matching common storage-engine block conventions.
2. **Snappy Block Codec:** Compatible with Google's Snappy block format (`snappy-compress`, `snappy-decompress`), widely used by LevelDB and RocksDB.
3. **SSTable Codec Dispatch (`CompressionCodec`):** Uniform `compress-block` / `decompress-block` helpers and wire codec tags (`0 = None`, `1 = LZ4`, `2 = Snappy`) with strict `max-output-len` DoS protection.

### Goals
- 100% observationally pure public API (`BytesView -> bytes` and `BytesView -> (Result bytes CompressError)`), using strictly local, non-escaping `bytes-builder` buffers for both output emission and bounded encoder hash tables.
- Exact byte-for-byte compatibility with standard LZ4 block and Snappy block decoders/encoders.
- Strict bounds checking and `max-output-len` DoS guards on every decompression path so corrupted or malicious blocks never trap or exhaust WasmGC memory.
- Proper handling of overlapping RLE back-references (`offset < match_len`, e.g., `offset = 1` repeating a single byte).
- Zero compiler changes and full dead-definition pruning (programs using only LZ4 pay zero WAT cost for Snappy).

### Non-Goals
- Streaming container formats (`LZ4 Frame` with content checksums / block independence flags, or `Snappy Framing` stream chunks).
- Entropy-coded high-ratio codecs (Zstd, Deflate/Gzip, Brotli — may be specified in a future RFC).
- Dictionary compression (trained zstd/LZ4 preset dictionaries).

---

## 2. Motivation for Functional KV, LSM-Trees, and SSTables

In an LSM-tree storage engine:
- **SSTable data blocks** store prefix-compressed sorted keys and structured values; fast block compression dramatically reduces disk footprint and WASI I/O latency while keeping point-lookup decompression latency in the tens of microseconds.
- **Purely functional compression on WasmGC:** Without `bytes-builder` (RFC-8), an LZ77 encoder updating a 4096-entry match hash table on every input byte would allocate an immutable tree or array copy per byte (`O(n log n)` or `O(n²)`). Using a **locally allocated, non-escaping `bytes-builder`** as the fixed-size scratch hash table and output buffer gives `O(n)` single-allocation performance while exposing a 100% pure, referentially transparent function signature.

---

## 3. Data Representation & Codec Specifications

### 3.1 Error & Codec ADTs

```clojure
(deftype CompressionCodec
  (NoCompression)
  (Lz4Block)
  (SnappyBlock))

(deftype CompressError
  (CorruptStream str)            ;; truncated token/literal/offset or invalid tag
  (InvalidBackRef i64 i64)       ;; offset, current-output-len
  (OutputLimitExceeded i64 i64)  ;; requested-or-actual-len, max-output-len
  (LengthMismatch i64 i64))      ;; expected-len, actual-len
```

Wire codec tags for SSTable block trailers (compatible with RFC-56 CRC32C trailer byte):
- `0i32` → `(NoCompression)`
- `1i32` → `(Lz4Block)`
- `2i32` → `(SnappyBlock)`

### 3.2 Bounded Local Hash Table Strategy (Pure Encapsulation)

Both LZ4 and Snappy encoders locate 4-byte match candidates using a **fixed-size 4096-entry hash table** (`HASH_BITS = 12`, `HASH_SIZE = 4096`):
- **Hash function (Knuth multiplicative hash on 4-byte LE word `w`):**
  `slot = (i32->i64-u (shr-u (* w -1640531535i32) 20i32))` (`w * 2654435761 >> 20`, yielding `0..=4095`).
- **Scratch storage (zero external mutation):**
  - Allocate a local `tbl = (bytes-builder-zeroed 16384)` (4096 × 4-byte LE `i32` offsets; or 8192 bytes using 16-bit relative offsets when input length `<= 65535`).
  - Store `pos + 1` (so `0` means empty slot without a separate initialization pass).
  - Read slot `s` via 4 `bytes-builder-get` calls (or 2 for `<= 64 KiB` mode) and update via `bytes-builder-set-i32-le`.
  - When encoding finishes, `tbl` goes out of scope (never frozen or returned) and is reclaimed by WasmGC, while the output `bytes-builder` is finalized via `bytes-builder-freeze` into an immutable `bytes`.

### 3.3 LZ4 Raw Block Format

Follows the official LZ4 Block Format specification:
- **Sequence layout:** `[token: 1B] [extra lit len: 0..kB] [literals: lit_len B] [offset: 2B LE] [extra match len: 0..mB]`
  - `token` high nibble (`shr-u tok 4`) = base literal length (`0..15`); if `15`, keep reading bytes adding each until a byte `< 255`.
  - `token` low nibble (`bit-and tok 15`) = base `match_len - 4` (`0..15`); if `15`, extend with `255`-run bytes just like literal length.
  - Last sequence ends right after literals (no offset/match fields).
- **Encoder constants:** `MIN_MATCH = 4`, `LAST_LITERALS = 5`, `MF_LIMIT = 12`, max back-reference distance `65535`. Inputs `< 13` bytes emit a single literal-only sequence.
- **Framed variant (`lz4-compress-framed` / `lz4-decompress-framed`):** Prepends the uncompressed byte length as a `uvarint` (RFC-55) so the decompressor can validate `uncompressed_len <= max_output_len` upfront and preallocate `(bytes-builder-with-capacity uncompressed_len)` for a zero-copy freeze!

### 3.4 Snappy Raw Block Format

Follows the official Snappy format description:
- **Header:** Uncompressed byte length encoded as unsigned LEB128 `uvarint` (RFC-55).
- **Element tags (low 2 bits of tag byte):**
  - `00` (**Literal**): upper 6 bits `n = (shr-u tag 2)`. If `n < 60`, literal length is `n + 1`; if `60..=63`, next `1..=4` little-endian bytes store `len - 1`.
  - `01` (**Copy-1**): `len = (+ (bit-and (shr-u tag 2) 7) 4)` (`4..=11`); 11-bit offset = `(bit-or (shl (bit-and tag 224) 3) next_byte)`.
  - `10` (**Copy-2**): `len = (+ (shr-u tag 2) 1)` (`1..=64`); 16-bit LE offset.
  - `11` (**Copy-4**): `len = (+ (shr-u tag 2) 1)` (`1..=64`); 32-bit LE offset.
- **Overlapping copy semantics:** For both LZ4 and Snappy, when `offset < match_len`, bytes are copied sequentially one byte at a time from `out[out_len - offset]` to `out[out_len]` via `bytes-builder-get` + `bytes-builder-push`, reproducing exact RLE pattern repetition.

---

## 4. Public API & Type Signatures (`std/compress.wilo`)

Dependencies: `std/option.wilo`, `std/result.wilo`, `std/bytes_view.wilo`, `std/encoding.wilo`. Internal helpers use `lz4--*`, `snappy--*`, and `compress--*`.

| Function | Type | Semantics |
| :--- | :--- | :--- |
| `codec-to-tag` | `(fn [CompressionCodec] i32)` | Maps codec ADT to wire byte (`0i32`, `1i32`, `2i32`) |
| `codec-from-tag` | `(fn [i32] (Option CompressionCodec))` | Decodes wire byte to codec ADT (`(None)` for unknown tags) |
| `lz4-compress` | `(fn [BytesView] bytes)` | Compresses `view` into raw LZ4 block format |
| `lz4-decompress` | `(fn [BytesView i64] (Result bytes CompressError))` | Decompresses raw LZ4 block enforcing `output_len <= max_output_len` |
| `lz4-compress-framed` | `(fn [BytesView] bytes)` | Compresses `view` with leading `uvarint` uncompressed length |
| `lz4-decompress-framed` | `(fn [BytesView i64] (Result bytes CompressError))` | Validates header `<= max_output_len`, decompresses, verifies exact `LengthMismatch` |
| `snappy-compress` | `(fn [BytesView] bytes)` | Compresses `view` into standard Snappy block format |
| `snappy-decompress` | `(fn [BytesView i64] (Result bytes CompressError))` | Validates header `<= max_output_len`, decompresses, verifies exact length |
| `compress-block` | `(fn [CompressionCodec BytesView] bytes)` | Uniform SSTable block compression (`NoCompression` returns `bytes-view-to-bytes`) |
| `decompress-block` | `(fn [CompressionCodec BytesView i64] (Result bytes CompressError))` | Uniform SSTable block decompression with `max_output_len` guard |

---

## 5. Complexity & Pure-Functional Invariants

1. **Time & space complexity:**
   - Compression: `O(n)` single pass over input with fixed `O(1)` (`16 KiB`) hash-table scratch buffer and one output `bytes-builder`.
   - Decompression: `O(output_len)` time and `O(output_len)` memory, bounded strictly by caller's `max_output_len`.
2. **Exact round-trip invariant:** For any `v : BytesView` and any codec `c`, `(= (decompress-block c (bytes-view-from-bytes (compress-block c v)) (bytes-view-len v)) (Ok (bytes-view-to-bytes v)))`.
3. **DoS & corruption resistance:**
   - Every literal read, length extension, and back-reference checks remaining input bytes and `out_len + count <= max_output_len` using overflow-safe arithmetic before writing.
   - `offset == 0` or `offset > out_len` always returns `(Err (InvalidBackRef offset out_len))` instead of trapping.
   - Framed LZ4 and Snappy additionally check that the final emitted byte count equals the declared header length (`LengthMismatch` otherwise).
4. **Tail recursion:** Sequence loops, literal copies, and back-reference copy loops are strictly tail-recursive (`return_call`), safely handling multi-megabyte blocks without Wasm stack overflow.

---

## 6. Example Usage: Compressing an SSTable Data Block

```clojure
;; Run with: wilo run std/option.wilo std/result.wilo std/bytes_view.wilo std/encoding.wilo std/compress.wilo app.wilo

(defn build-sample-block [] -> bytes
  (let [b (bytes-builder-new)
        chunk (bytes-from-str "user:000001:profile:active;")]
    (letrec [repeat (fn [^i64 n] -> bytes
                      (if (= n 0)
                        (bytes-builder-freeze b)
                        (do
                          (bytes-builder-push-bytes b chunk)
                          (repeat (- n 1)))))]
      (repeat 64))))

(defn main []
  (let [raw (build-sample-block)
        raw-view (bytes-view-from-bytes raw)
        lz4-buf (compress-block (Lz4Block) raw-view)
        snp-buf (compress-block (SnappyBlock) raw-view)]
    ;; Repetitive block compresses well below raw length
    (assert (< (bytes-len lz4-buf) (bytes-len raw)))
    (assert (< (bytes-len snp-buf) (bytes-len raw)))
    (match (decompress-block (Lz4Block) (bytes-view-from-bytes lz4-buf) 65536)
      [(Ok out) (assert (= out raw))]
      [(Err _) (assert false)])
    (match (decompress-block (SnappyBlock) (bytes-view-from-bytes snp-buf) 65536)
      [(Ok out) (assert (= out raw))]
      [(Err _) (assert false)])
    (println "RFC57_OK")))
```

---

## 7. Testing & Verification Plan

1. **Round-trip & corpus tests (`tests/storage_compress.rs`):**
   - Empty input (`0` bytes), tiny inputs (`1..=16` bytes below `MF_LIMIT`), incompressible pseudo-random bytes, highly repetitive RLE data (triggering `offset = 1, 2, 3` overlapping copies), multi-byte extended literal/match lengths (`>= 270` bytes triggering `255` extension runs), and `> 64 KiB` inputs (verifying LZ4 `<= 65535` distance limit and Snappy Copy-4).
2. **Cross-codec wire compatibility:**
   - Known golden compressed byte vectors generated by reference `lz4` and `snappy` implementations decompressed by `std/compress.wilo` and verified byte-for-byte.
3. **Adversarial & fuzz-style error tests:**
   - Truncated input at every byte boundary of a valid compressed block → `(Err (CorruptStream ...))`.
   - Zero offset (`offset = 0`) and out-of-range offset (`offset > out_len`) → `(Err (InvalidBackRef ...))`.
   - Zip-bomb / huge header length (`max_output_len = 1024`, declared or expanded length `> 1024`) → `(Err (OutputLimitExceeded ...))` without allocating the declared size.
   - Trailing extra bytes or short output relative to Snappy/LZ4-framed header → `(Err (LengthMismatch ...))`.
4. **Benchmark (`bench/micro_tests/compress_4k.wilo`):**
   - Compress and decompress 4 KiB SSTable-style sorted key-value blocks with both LZ4 and Snappy under `wasmtime`.
