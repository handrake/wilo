# RFC-67: Immutable Static Membership Filters: Xor and Ribbon Filters (`std/ribbon.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-7 (`docs/rfcs/rfc-7.md`), RFC-8 (`docs/rfcs/rfc-8.md`), RFC-56 (`docs/rfcs/rfc-56.md`), RFC-58 (`docs/rfcs/rfc-58.md`), RFC-66 (`docs/rfcs/rfc-66.md`)
- **Target:** Pure-Wilo immutable 8-bit/16-bit Xor filters and banded Ribbon filters (`std/ribbon.wilo`) with automatic RFC-66 Bloom fallback

---

## 1. Summary

Standard and blocked Bloom filters (RFC-66) require `~10–14` bits per key to achieve a `~1%` false-positive rate because they support dynamic insertion even though SSTable files in an LSM tree are **immutable once written**. Static membership filters exploit full knowledge of the key set at flush/compaction time to approach the information-theoretic lower bound (`log₂(1 / FPR)` bits per key).

RFC-67 introduces **`std/ribbon.wilo`**, a pure-Wilo module implementing two state-of-the-art immutable static filters backed by flat WasmGC `bytes` arrays, constructed once via freeze-on-exit `array-builder` (RFC-58) and `bytes-builder` (RFC-8):

1. **Xor Filters (`XorFilter` — Xor8 and Xor16):** Uses 3-way bipartite hypergraph peeling to store `r`-bit fingerprints (`r ∈ {8, 16}`) in `1.23 * n` slots (`~9.84` bits/key at `0.39%` FPR for Xor8; `~19.68` bits/key at `0.0015%` FPR for Xor16). Queries perform exactly **3 array reads and 2 XORs**.
2. **Ribbon Filters (`RibbonFilter` — Banded Gaussian Elimination, `w = 64`):** Solves a sparse banded linear system over `GF(2)` with ribbon width `64`, achieving `~1.03–1.07x` space overhead (`~7.5–8.6` bits/key at `0.4%–1%` FPR, saving **25–30% RAM** vs Bloom filters) with contiguous 64-slot cache-friendly queries.
3. **Unified `StaticFilter` with Automatic Fallback:** Wraps `XorFilter`, `RibbonFilter`, or an RFC-66 `BlockedBloomFilter`. If a degenerate hash seed causes peeling or Gaussian elimination to fail after `max-retries` deterministic seed attempts, `static-filter-build` falls back seamlessly to `BlockedBloomFilter` so SSTable flushes never fail.

### Goals
- **25–30% lower RAM overhead** per key at equivalent FPR compared to RFC-66 Bloom filters for SSTable filter blocks pinned in memory.
- **O(1) allocation-free queries** directly over immutable `bytes` (`$bytes`).
- **Purely functional external API:** All scratch tables (`array-builder` for peeling/pivots, `bytes-builder` for solution packing) are strictly internal and frozen or discarded before returning.
- **Guaranteed construction termination:** Deterministic seed retry loop + automatic fallback to `BlockedBloomFilter` guarantees 100% SSTable flush reliability.
- **Deterministic SSTable binary format** with CRC32C verification (RFC-56).

### Non-Goals
- Incremental updates or merging two static filters without re-reading keys (static filters are rebuilt during compaction).
- 3-wise Binary Fuse filters with 4-wise variants (may be added later as an additional `StaticFilter` variant without breaking the wire format).
- Variable-bit-width fractional fingerprints (e.g., 7.3-bit Ribbon via fractional row scaling); RFC-67 starts with clean byte-aligned 8-bit (`Fp8`) and 16-bit (`Fp16`) fingerprints for fast WasmGC indexing.

---

## 2. Motivation for Functional KV, LSM, and MemTable Engines

In a multi-level LSM tree (e.g., 90% of keys residing in the bottom two levels), filter blocks often dominate total RAM usage:
- **MemTable & L0:** Small, short-lived, latency-sensitive — RFC-66 `BlockedBloomFilter` excels due to fast `O(n)` build time.
- **L1..Lmax SSTables:** Large, long-lived, compacted asynchronously — **Ribbon** and **Xor** filters cut filter memory by 25–30% while keeping point-lookup queries O(1) and allocation-free.
- **WasmGC efficiency:** A 1,000,000-key Ribbon8 filter occupies ~1.05 MiB inside a single `$bytes` array, with zero object-graph traversal during GC cycles.

---

## 3. Data Representation & WasmGC Layout

### 3.1 Core Types

```clojure
(deftype FingerprintWidth
  (Fp8)    ;; 8-bit fingerprint,  FPR = 1/256   (~0.39%)
  (Fp16))  ;; 16-bit fingerprint, FPR = 1/65536 (~0.0015%)

(deftype RibbonError
  (RibbonConstructionFailed)
  (RibbonBadMagic)
  (RibbonUnsupportedVersion i32)
  (RibbonInvalidParams)
  (RibbonTruncated)
  (RibbonChecksumMismatch))

(defrecord XorFilter
  [^FingerprintWidth width
   ^i64 block-len       ;; slots per 1/3 segment (total slots = 3 * block-len)
   ^i64 seed
   ^bytes fingerprints])

(defrecord RibbonFilter
  [^FingerprintWidth width
   ^i64 num-slots       ;; total solution rows (>= num-starts + 63)
   ^i64 num-starts      ;; valid start-row range for keys
   ^i64 seed
   ^bytes solution])    ;; num-slots * (1 or 2) bytes

(deftype StaticFilterStrategy
  (StrategyXor FingerprintWidth)
  (StrategyRibbon FingerprintWidth i64) ;; width, overhead-permille (e.g., 1050 = 1.05x)
  (StrategyBlockedBloom i64))           ;; bits-per-key

(deftype StaticFilter
  (StaticXor XorFilter)
  (StaticRibbon RibbonFilter)
  (StaticBloomFallback BlockedBloomFilter))
```

### 3.2 Xor Filter Peeling & Assignment Algorithm

Given `n` unique 64-bit hashes (duplicates are ignored/deduplicated during ingestion via `OrdSet` or hash-sorting so identical keys never create unpeelable 2-cycles):
1. Set `cap = (+ (floor (* 1.23 (i64->f64 n))) 32)` and `block-len = (max 1 (/ (+ cap 2) 3))` (`total = 3 * block-len`).
2. For each hash `h`, compute mixed hash `m = (ribbon--mix64 h seed)` and 3 segment indices:
   - `h0 = (ribbon--fast-range (shr-u m 0) block-len)`
   - `h1 = (+ block-len (ribbon--fast-range (rotl m 21) block-len))`
   - `h2 = (+ (* 2 block-len) (ribbon--fast-range (rotl m 42) block-len))`
3. Using RFC-58 `array-builder` (`counts: array-builder i32`, `xormask: array-builder i64`), accumulate degree counts and XOR-sum of hashes per slot.
4. **Peeling phase:** Initialize a queue of all slots with `count == 1`. Pop slot `s`, push `(m, s)` onto a peel stack, and decrement counts / XOR-out `m` from all 3 slots of `m`, enqueuing any neighbor that drops to degree 1.
   - If peeled count `< n`, retry with `seed' = (ribbon--next-seed seed)`.
5. **Assignment phase:** Allocate `fp-buf = (bytes-builder-zeroed (* total fp-bytes))`. Pop `(m, s)` in reverse peel order and assign:
   `fp[s] = fingerprint(m) XOR fp[h0] XOR fp[h1] XOR fp[h2]` (excluding `s`).
   Freeze `fp-buf` with zero-copy `bytes-builder-freeze`.
6. **Query (`xor-may-contain-hash?`):** Compute `h0, h1, h2`, read 3 fingerprints from `fingerprints`, check `(= (bit-xor (bit-xor fp0 fp1) fp2) (ribbon--fp width m))`.

### 3.3 Ribbon Filter Banded Gaussian Elimination (`w = 64`)

1. Choose `num-slots = (max 64 (/ (* n overhead-permille) 1000))` (default `overhead-permille = 1050` for 5% overhead; `num-starts = (+ (- num-slots 64) 1)`).
2. For each hash `h`, derive from `m = (ribbon--mix64 h seed)`:
   - `start = (ribbon--fast-range m num-starts)` (`0 <= start <= num-slots - 64`)
   - `coeff = (bit-or (ribbon--mix64 m 0x9e3779b97f4a7c15) 1)` (64-bit row mask with bit 0 set so pivot is guaranteed non-zero)
   - `rhs = (ribbon--fp width m)` (`8` or `16` bits)
3. **Incremental Banded Elimination (on-the-fly):** Maintain two internal RFC-58 `array-builder`s of length `num-slots`: `pivots: array-builder i64` (initialized to `0`) and `rhs-arr: array-builder i32`.
   - While `coeff != 0`:
     - If `pivots[start] == 0`, store `pivots[start] = coeff`, `rhs-arr[start] = rhs`, break (inserted).
     - Otherwise XOR-reduce: `coeff = (bit-xor coeff pivots[start])`, `rhs = (bit-xor rhs rhs-arr[start])`.
     - If `coeff == 0`: if `rhs == 0`, redundant (ok); else inconsistent → abort attempt and retry with next seed.
     - Advance `tz = (ctz coeff)`, `start = (+ start tz)`, `coeff = (shr-u coeff tz)`.
4. **Back-substitution:** Walk `i` from `num-slots - 1` down to `0`, maintaining a 64-bit sliding state window per fingerprint bit (`state[b]` for `b in 0..width`). Compute each solution bit using `popcnt` parity `(bit-and (popcnt (bit-and pivot state[b])) 1)` XORed with `(bit-and (shr-u rhs b) 1)`, pack into `bytes-builder-zeroed`, and freeze into `solution: bytes`.
5. **Query (`ribbon-may-contain-hash?`):** Compute `(start, coeff, expected-fp)`. Loop over set bits of `coeff` using `tz = (ctz rem)` and `rem = (bit-and rem (- rem 1))` (only ~32 iterations on average, all within a single 64-byte or 128-byte contiguous span of `solution`), XORing `solution[start + tz]`, and compare against `expected-fp`.

### 3.4 Binary Wire Format

| Offset | Size | Field | Value / Semantics |
| :--- | :--- | :--- | :--- |
| `0` | 4 | `magic` | `0x46545357` (`"WSTF"`) |
| `4` | 1 | `version` | `1` |
| `5` | 1 | `variant` | `0` = Xor8, `1` = Xor16, `2` = Ribbon8, `3` = Ribbon16, `4` = BlockedBloomFallback |
| `6` | 2 | `flags` | Reserved (`0`) |
| `8` | 8 | `seed` | 64-bit hash seed |
| `16` | 8 | `dim1` | `block_len` (Xor) or `num_slots` (Ribbon) |
| `24` | 8 | `dim2` | `0` (Xor) or `num_starts` (Ribbon) |
| `32` | `N` | `payload` | Raw `fingerprints` / `solution` bytes (or nested RFC-66 bytes for variant `4`) |
| `32+N` | 4 | `crc32c` | RFC-56 CRC32C over `[0, 32 + N)` |

---

## 4. Public API & Type Signatures

`std/ribbon.wilo` loads after `std/option.wilo`, `std/result.wilo`, `std/bytes_view.wilo`, `std/checksum.wilo`, `std/bitset.wilo`, and `std/bloom.wilo`. Internal helpers use `ribbon--*`.

| Function | Signature | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `xor-build-from-hashes` | `(fn [(array i64) FingerprintWidth i64 i32] (Result XorFilter RibbonError))` | `O(n)` exp. | Builds Xor8/Xor16 from unique hashes with `(width, seed, max-retries)` |
| `xor-may-contain-hash?` | `(fn [XorFilter i64] bool)` | `O(1)` | 3 reads + 2 XORs, zero allocations |
| `xor-may-contain?` | `(fn [XorFilter BytesView] bool)` | `O(L)` | Hashes `BytesView` with `xxh64-view` and probes |
| `ribbon-build-from-hashes` | `(fn [(array i64) FingerprintWidth i64 i64 i32] (Result RibbonFilter RibbonError))` | `O(n)` exp. | Builds Ribbon8/Ribbon16 with `(width, overhead-permille, seed, max-retries)` |
| `ribbon-may-contain-hash?` | `(fn [RibbonFilter i64] bool)` | `O(1)` | Contiguous 64-slot XOR probe, zero allocations |
| `ribbon-may-contain?` | `(fn [RibbonFilter BytesView] bool)` | `O(L)` | Hashes `BytesView` and probes |
| `static-filter-build-hashes` | `(fn [(array i64) StaticFilterStrategy i64] StaticFilter)` | `O(n)` exp. | Deduplicates hashes, builds requested static filter, falls back to `BlockedBloomFilter` on retry exhaustion |
| `static-filter-build-views` | `(fn [(array BytesView) StaticFilterStrategy i64] StaticFilter)` | `O(n * L)` | Hashes views and delegates to `static-filter-build-hashes` |
| `static-filter-may-contain-hash?` | `(fn [StaticFilter i64] bool)` | `O(1)` | Dispatches probe across `StaticXor` / `StaticRibbon` / `StaticBloomFallback` |
| `static-filter-may-contain?` | `(fn [StaticFilter BytesView] bool)` | `O(L)` | Convenience probe on `BytesView` |
| `static-filter-byte-size` | `(fn [StaticFilter] i64)` | `O(1)` | Returns payload byte footprint |
| `static-filter-encode` | `(fn [StaticFilter] bytes)` | `O(m)` | Serializes any `StaticFilter` variant with CRC32C |
| `static-filter-decode` | `(fn [BytesView] (Result StaticFilter RibbonError))` | `O(m)` | Validates header + CRC32C and decodes `StaticFilter` |

---

## 5. Complexity & Pure-Functional Invariants

1. **Duplicate-Hash Safety:** `static-filter-build-hashes` deduplicates sorted 64-bit hashes before running peeling or Gaussian elimination. Duplicate keys with identical hashes would otherwise form an unpeelable 2-cycle (Xor) or duplicate equation (Ribbon); deduplication guarantees construction succeeds on the first seed with `> 99.9%` probability.
2. **Scoped Builder Hygiene:** Scratch `array-builder` instances used for peeling stacks and Gaussian pivot rows live strictly inside `ribbon--try-build-*` and are never exposed in any return type. The resulting `bytes` buffer is frozen once and immutable forever.
3. **Zero False Negatives:** Guaranteed for every input key across all three `StaticFilter` variants, including fallback.
4. **Memory Comparison (100,000 keys, ~0.4% FPR):**
   - `BloomFilter` (12 bits/key): `~150 KiB`
   - `Xor8` (`1.23 * 8 = 9.84` bits/key): `~123 KiB` (**18% smaller**)
   - `Ribbon8` (`1.05 * 8 = 8.40` bits/key): `~105 KiB` (**30% smaller**)
5. **Empty Input Handling:** Empty key sets (`n == 0`) emit a compact 1-slot/1-block filter that returns `false` for all queries without invoking peeling or elimination.

---

## 6. Example Usage

```clojure
;; Build a Ribbon8 static filter for an L2 SSTable, falling back to BlockedBloom if needed.
(defn build-l2-filter [^(array BytesView) keys] -> bytes
  (let [strategy (StrategyRibbon (Fp8) 1050)
        flt (static-filter-build-views keys strategy 0x243f6a8885a308d3)]
    (static-filter-encode flt)))

(defn query-l2-filter [^bytes wire ^BytesView key] -> bool
  (match (static-filter-decode (bytes-view-all wire))
    [(Ok flt) (static-filter-may-contain? flt key)]
    [(Err _) (unreachable)]))
```

---

## 7. Testing & Verification Plan

1. **Recall & FPR accuracy (`tests/ribbon.rs`):** Test `n ∈ {0, 1, 2, 63, 64, 65, 1000, 50_000}` for `Xor8`, `Xor16`, `Ribbon8`, and `Ribbon16`; assert 0 false negatives and verify empirical FPR matches `1/256 ± 0.1%` (Fp8) and `<= 0.01%` (Fp16).
2. **Duplicate-key stress test:** Pass arrays containing heavy duplicate keys (e.g., 50% duplicates) to `static-filter-build-views`; verify clean deduplication and 100% recall.
3. **Fallback path test:** Force `max-retries = 0` or adversarial zero-slack overhead (`overhead-permille = 1000` on small `n`) to exercise `StaticBloomFallback`, verifying serialization/deserialization preserves `StaticBloomFallback` and 0 false negatives.
4. **Wire format corruption tests:** Validate `RibbonBadMagic`, `RibbonUnsupportedVersion`, `RibbonTruncated`, and `RibbonChecksumMismatch`.
5. **Space & latency benchmark:** `bench/micro_tests/static_filter.wilo` comparing RAM footprint and 1M probe latency across `BlockedBloomFilter`, `Xor8`, and `Ribbon8`.
