# RFC-66: Immutable Bloom Filters and Partitioned Prefix Filters (`std/bloom.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-8 (`docs/rfcs/rfc-8.md`), RFC-54 (`docs/rfcs/rfc-54.md`), RFC-56 (`docs/rfcs/rfc-56.md`), RFC-58 (`docs/rfcs/rfc-58.md`)
- **Target:** Pure-Wilo immutable Kirsch-Mitzenmacher Bloom filters, 512-bit cache-line blocked Bloom filters, and prefix filters (`std/bloom.wilo`) backed by `bytes`

---

## 1. Summary

Point lookups and prefix seeks in a Log-Structured Merge-tree (LSM) storage engine must probe multiple immutable SSTable files across levels before concluding that a key does not exist. Reading index and data blocks from disk (or WASI files) for missing keys dominates tail latency and read amplification.

RFC-66 specifies **`std/bloom.wilo`**, a pure-Wilo standard library module providing three immutable probabilistic set-membership filters built on top of RFC-8 packed `bytes` and RFC-56 64-bit hashing:

1. **Standard Bloom Filter (`BloomFilter`):** Uses Kirsch-Mitzenmacher double hashing (`h_i = h1 + i * h2`) over a flat immutable `bytes` bit array for textbook false-positive rates (`FPR ≈ (1 - e^{-kn/m})^k`).
2. **Cache-Line Blocked Bloom Filter (`BlockedBloomFilter`):** Partitions the bit array into 512-bit (64-byte) blocks aligned to CPU cache lines. Every probe touches **exactly one** 64-byte block, cutting cache misses per query from `k` (typically 7–10) down to 1.
3. **Partitioned Prefix Bloom Filter (`PrefixBloom`):** Pairs a `BlockedBloomFilter` with a caller-provided prefix extractor `(fn [BytesView] BytesView)` so LSM range iterators can skip entire SSTables when no keys share the target prefix.

All filters are built in a **single pass** using freeze-on-exit `bytes-builder` (RFC-8) and frozen into strictly immutable `bytes` forever, with zero external Rust dependencies and deterministic binary serialization for SSTable filter blocks.

### Goals
- **Zero false negatives:** If a key (or its extracted prefix) was included during construction, `*-may-contain?` always returns `true`.
- **Allocation-free O(k) queries:** Probing reads directly from the immutable `$bytes` WasmGC array using tail-recursive loops (`return_call`), allocating zero heap objects.
- **Single-pass zero-copy construction:** Allocates the exact bit buffer via `bytes-builder-zeroed`, sets bits in place, and finalizes with zero-copy `bytes-builder-freeze`.
- **Deterministic binary format:** Stable little-endian wire encoding (including magic, version, seed, and parameters) for embedding inside SSTable filter blocks and round-tripping via `ByteCursor` (RFC-54).
- **Zero compiler changes:** Pure Wilo module using `bloom--*` internal helpers and `match` destructuring.

### Non-Goals
- Dynamic in-place insertion into an already-built filter (violates Wilo immutability; use incremental MemTable filters or rebuild on SSTable flush).
- Counting Bloom filters or deletion support (see RFC-69 for range tombstones and RFC-70 for Count-Min Sketches).
- Static space-optimal filters (Xor / Ribbon filters are specified in RFC-67).
- SIMD (`v128`) accelerated block probing (deferred to a future SIMD RFC).

---

## 2. Motivation for Functional KV, LSM, and MemTable Engines

In a purely functional LSM engine built in Wilo:
- **SSTable read rejection:** At 10 bits/key (`FPR ≈ 0.82%` standard, `≈ 1.0%` cache-line blocked), a Bloom filter eliminates ~99% of unnecessary SSTable data-block reads on negative point lookups.
- **Prefix-seek acceleration:** Many KV workloads structure keys as `<table_id>:<tenant_id>:<row_key>`. Without a prefix filter, `Seek(prefix)` must descend into every overlapping SSTable. `PrefixBloom` lets iterators reject non-matching SSTables in a single 64-byte block probe.
- **WasmGC ergonomics:** Representing a 10,000-key filter as a single 12.5 KiB immutable `$bytes` array creates **one** GC heap object instead of thousands of tree/bit nodes, minimizing GC marking overhead and allowing direct storage in the RFC-68 block cache.

---

## 3. Data Representation & WasmGC Layout

### 3.1 Core Types

```clojure
;; Filter variant tag for binary headers and polymorphic dispatch.
(deftype BloomKind
  (BloomStandard)
  (BloomBlocked512))

;; Decode / construction error cases.
(deftype BloomError
  (BloomBadMagic)
  (BloomUnsupportedVersion i32)
  (BloomInvalidParams)
  (BloomTruncated)
  (BloomChecksumMismatch))

;; Standard Kirsch-Mitzenmacher Bloom filter over immutable bytes.
(defrecord BloomFilter
  [^i64 bit-len
   ^i32 num-probes
   ^i64 seed
   ^bytes bits])

;; 512-bit (64-byte) cache-line blocked Bloom filter.
(defrecord BlockedBloomFilter
  [^i64 num-blocks
   ^i32 num-probes
   ^i64 seed
   ^bytes bits])

;; Prefix Bloom filter pairing a blocked filter with a pure extractor.
(defrecord PrefixBloom
  [^BlockedBloomFilter filter
   ^(fn [BytesView] BytesView) extract-prefix])
```

- **WasmGC heap layout:** `BloomFilter` and `BlockedBloomFilter` each lower to a single compact WasmGC `struct` (`(field i64) (field i32) (field i64) (field (ref $bytes))`), pointing to one packed `(array (mut i8))` buffer. `PrefixBloom` adds one unboxed closure reference `(ref $clo_N)`.
- **Bit addressing:** Bit index `b` lives at byte `shr-u b 3` and bit mask `shl 1i32 (i64->i32 (bit-and b 7))`.
- **Blocked layout:** `BlockedBloomFilter` stores `num-blocks * 64` bytes (`num-blocks >= 1`). Block `blk` occupies byte offsets `[blk * 64, blk * 64 + 64)`, containing 512 bits (`0..511`).

### 3.2 Double-Hashing & Probing Algorithms

Given a 64-bit key hash `h = (xxh64-view key seed)` (RFC-56):
- Split `h` into two 32-bit unsigned components:
  - `h1 = (i32->i64-u (i64->i32 h))` (low 32 bits)
  - `h2 = (shr-u h 32)` (high 32 bits; if `(= h2 0)`, substitute `0x9e3779b9` to prevent zero stride)
- **Standard Bloom (`BloomFilter`):** For probe `i` in `0 ..< num-probes`:
  - `bit = (bloom--mod-u64 (+ h1 (* i h2)) bit-len)` (using unsigned reduction via `(bit-and ...)` or `bloom--fast-range` Lemire multiply-shift when `bit-len <= 2^32`).
- **512-bit Blocked Bloom (`BlockedBloomFilter`):**
  1. Select block index `blk = (bloom--fast-range h1 num-blocks)` (`0 <= blk < num-blocks`).
  2. Mix `h2` with `(rotl h2 17)` for step delta `delta`.
  3. For probe `i` in `0 ..< num-probes`:
     - `local-bit = (bit-and (+ h2 (* i delta)) 511)`
     - Access byte `(+ (shl blk 6) (shr-u local-bit 3))` and mask `(shl 1i32 (i64->i32 (bit-and local-bit 7)))`.
  - All `num-probes` probes stay strictly inside the 64-byte slice of block `blk`.

### 3.3 Deterministic Binary Wire Format (SSTable Filter Block)

All multi-byte integers are little-endian:

| Offset | Size | Field | Value / Semantics |
| :--- | :--- | :--- | :--- |
| `0` | 4 | `magic` | `0x4D4C4257` (`"WBLM"`) |
| `4` | 1 | `version` | `1` |
| `5` | 1 | `kind` | `0` = `BloomStandard`, `1` = `BloomBlocked512` |
| `6` | 2 | `num_probes` | Unsigned `u16` (`1..=30`) |
| `8` | 8 | `seed` | 64-bit hash seed |
| `16` | 8 | `dim` | `bit_len` (Standard) or `num_blocks` (Blocked512) |
| `24` | `N` | `bits` | Raw byte payload (`ceil(bit_len / 8)` or `num_blocks * 64`) |
| `24+N` | 4 | `crc32c` | RFC-56 CRC32C checksum over bytes `[0, 24 + N)` |

`PrefixBloom` serializes its underlying `BlockedBloomFilter`; on decode, the caller supplies the schema's prefix extractor function to reconstruct `PrefixBloom`.

---

## 4. Public API & Type Signatures

`std/bloom.wilo` loads after `std/option.wilo`, `std/result.wilo`, `std/bytes_view.wilo`, `std/checksum.wilo`, and `std/bitset.wilo`. Internal helpers use `bloom--*`; all public functions destructure records via `match`.

| Function | Signature | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `bloom-optimal-bits` | `(fn [i64 i64] i64)` | `O(1)` | Given `(expected-keys bits-per-key)`, returns bit count (min 64, rounded to multiple of 8) |
| `bloom-optimal-probes` | `(fn [i64] i32)` | `O(1)` | Returns optimal `k = clamp(round(bits_per_key * 0.693147), 1, 30)` |
| `bloom-build-from-hashes` | `(fn [(array i64) i64 i64] BloomFilter)` | `O(n * k)` | Builds `BloomFilter` from pre-hashed 64-bit keys, `bits-per-key`, and `seed` |
| `bloom-build-views` | `(fn [(array BytesView) i64 i64] BloomFilter)` | `O(n * (L + k))` | Hashes each `BytesView` via `xxh64-view` and builds `BloomFilter` |
| `bloom-may-contain-hash?` | `(fn [BloomFilter i64] bool)` | `O(k)` | Allocation-free probe by precomputed 64-bit hash |
| `bloom-may-contain?` | `(fn [BloomFilter BytesView] bool)` | `O(L + k)` | Hashes `key` with filter's `seed` and probes |
| `bloom-bit-len` | `(fn [BloomFilter] i64)` | `O(1)` | Returns total bit capacity |
| `bloom-num-probes` | `(fn [BloomFilter] i32)` | `O(1)` | Returns probe count `k` |
| `bloom-byte-size` | `(fn [BloomFilter] i64)` | `O(1)` | Returns underlying `bytes-len` |
| `bloom-encode` | `(fn [BloomFilter] bytes)` | `O(m)` | Serializes filter with header + CRC32C trailer |
| `bloom-decode` | `(fn [BytesView] (Result BloomFilter BloomError))` | `O(m)` | Validates magic, version, kind, CRC32C, and returns immutable `BloomFilter` |
| `blocked-bloom-build-from-hashes` | `(fn [(array i64) i64 i64] BlockedBloomFilter)` | `O(n * k)` | Single-pass 512-bit blocked filter construction (`bits-per-key`, `seed`) |
| `blocked-bloom-build-views` | `(fn [(array BytesView) i64 i64] BlockedBloomFilter)` | `O(n * (L + k))` | Hashes `BytesView` keys and builds `BlockedBloomFilter` |
| `blocked-bloom-may-contain-hash?` | `(fn [BlockedBloomFilter i64] bool)` | `O(k)` | Single cache-line probe, zero heap allocations |
| `blocked-bloom-may-contain?` | `(fn [BlockedBloomFilter BytesView] bool)` | `O(L + k)` | Hashes `key` and probes its single 64-byte block |
| `blocked-bloom-byte-size` | `(fn [BlockedBloomFilter] i64)` | `O(1)` | Returns `num-blocks * 64` |
| `blocked-bloom-encode` | `(fn [BlockedBloomFilter] bytes)` | `O(m)` | Serializes blocked filter with header + CRC32C |
| `blocked-bloom-decode` | `(fn [BytesView] (Result BlockedBloomFilter BloomError))` | `O(m)` | Validates and decodes a `BlockedBloomFilter` |
| `prefix-bloom-build` | `(fn [(array BytesView) (fn [BytesView] BytesView) i64 i64] PrefixBloom)` | `O(n * (L + k))` | Extracts prefixes via `extract-prefix` and builds `PrefixBloom` |
| `prefix-bloom-may-contain-prefix?` | `(fn [PrefixBloom BytesView] bool)` | `O(L + k)` | Probes an already-extracted prefix directly |
| `prefix-bloom-may-contain-key?` | `(fn [PrefixBloom BytesView] bool)` | `O(L + k)` | Applies `extract-prefix` to `key` and probes |
| `prefix-bloom-encode` | `(fn [PrefixBloom] bytes)` | `O(m)` | Encodes the underlying `BlockedBloomFilter` |
| `prefix-bloom-decode` | `(fn [BytesView (fn [BytesView] BytesView)] (Result PrefixBloom BloomError))` | `O(m)` | Decodes filter bytes and binds `extract-prefix` |

---

## 5. Complexity & Pure-Functional Invariants

1. **Strict Post-Freeze Immutability:** `bytes-builder` is allocated inside `bloom--build-raw`, populated in a single tail-recursive pass over input hashes, and finalized via `bytes-builder-freeze` before returning. No mutable handle ever escapes `std/bloom.wilo`.
2. **Zero False Negatives:** Guaranteed mathematically because query bit positions are a pure deterministic function of `(hash, dim, num-probes)`.
3. **Empty Filter Safety:** Building from an empty input `(array)` produces a valid 1-block (or 64-bit) all-zero filter for which every query returns `false`, avoiding division-by-zero or empty-slice traps.
4. **Tail-Call Discipline:** Both bit-setting loops during construction and bit-probing loops during queries are tail-recursive (`return_call`), running in `O(1)` Wasm stack space.
5. **Memory Footprint:** At 10 bits/key, 100,000 keys occupy ~125 KiB in a single `$bytes` object (`BlockedBloomFilter`: `ceil(1_000_000 / 512) = 1954` blocks = 125,056 bytes).

---

## 6. Example Usage

```clojure
;; Build a blocked Bloom filter and a 4-byte PrefixBloom during SSTable flush.
(defn sstable-build-filters [^(array BytesView) keys] -> (tuple BlockedBloomFilter PrefixBloom)
  (let [seed 0x517cc1b727220a95
        point-bf (blocked-bloom-build-views keys 10 seed)
        prefix-fn (fn [^BytesView k] -> BytesView
                    (if (>= (bytes-view-len k) 4)
                      (bytes-view-slice k 0 4)
                      k))
        pref-bf (prefix-bloom-build keys prefix-fn 10 seed)]
    (tuple point-bf pref-bf)))

(defn sstable-roundtrip-check [^BlockedBloomFilter bf ^BytesView hit ^BytesView miss]
  (let [wire (blocked-bloom-encode bf)
        decoded (blocked-bloom-decode (bytes-view-all wire))]
    (match decoded
      [(Ok bf2)
       (do
         (assert (blocked-bloom-may-contain? bf2 hit))
         (let [maybe-miss (blocked-bloom-may-contain? bf2 miss)]
           maybe-miss))]
      [(Err _) (unreachable)])))
```

---

## 7. Testing & Verification Plan

1. **Zero-false-negative suite (`tests/bloom.rs`):** Insert `N ∈ {0, 1, 7, 100, 10_000}` keys into `BloomFilter`, `BlockedBloomFilter`, and `PrefixBloom`; assert 100% recall on every inserted key/prefix.
2. **Empirical FPR verification:** Probe `100_000` disjoint keys against a `10_000`-key filter at 10 bits/key; assert observed FPR `< 1.2%` for `BloomFilter` and `< 1.6%` for `BlockedBloomFilter`.
3. **Wire format & corruption tests:** Verify `encode -> decode` exact equality; test flipped payload bit (`BloomChecksumMismatch`), bad magic (`BloomBadMagic`), unknown version (`BloomUnsupportedVersion`), truncated buffer (`BloomTruncated`), and zero `num_probes` (`BloomInvalidParams`).
4. **Prefix extraction tests:** Verify `prefix-bloom-may-contain-key?` and `prefix-bloom-may-contain-prefix?` agree for shared prefixes and reject disjoint prefixes.
5. **Benchmark:** `bench/micro_tests/bloom_probe.wilo` measuring build throughput and 1M negative probes on `BlockedBloomFilter` vs `BloomFilter` under `wasmtime`, confirming zero per-probe GC allocations.
