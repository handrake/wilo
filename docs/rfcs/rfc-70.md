# RFC-70: Persistent Sets (`std/ordset.wilo`, `std/hashset.wilo`) and Streaming Sketches (`std/sketch.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-11 (`docs/rfcs/rfc-11.md`), RFC-56 (`docs/rfcs/rfc-56.md`), RFC-58 (`docs/rfcs/rfc-58.md`), RFC-61 (`docs/rfcs/rfc-61.md`)
- **Target:** Zero-overhead persistent sets (`OrdSet`, `HashSet`) exploiting `unit` elision, plus immutable streaming sketches (Count-Min Sketch, HyperLogLog++) in `std/sketch.wilo`

---

## 1. Summary

Storage engines constantly track sets of identifiers (active SSTable file numbers, live MVCC snapshots, pinned compaction inputs, deduplicated key sets) and estimate aggregate statistics over millions of keys (distinct-key cardinality per SSTable, cross-level overlap for compaction scoring, and hot-key frequency detection for caching and throttling).

RFC-70 adds three pure-Wilo standard library modules:

1. **`std/ordset.wilo` (`(OrdSet k)`):** A persistent ordered set implemented as a zero-overhead thin wrapper over RFC-61 `(BTreeMap k unit)`, exploiting Wilo's compiler-level **zero-sized `unit` elision** so value slots consume **zero bytes** on the WasmGC heap.
2. **`std/hashset.wilo` (`(HashSet k)`):** A persistent unordered hash set implemented as a zero-overhead thin wrapper over RFC-11 `(HashMap k unit)`, similarly eliding all `unit` fields in `HashLeaf` and `HashCollision`.
3. **`std/sketch.wilo` (`CountMinSketch` & `HyperLogLog`):** Two compact, immutable, mergeable probabilistic streaming sketches backed by flat WasmGC `bytes` arrays and RFC-56 64-bit hashing, supporting both single-pass freeze-on-exit construction (during SSTable flush) and pure functional algebraic merging (during LSM compaction).

### Goals
- **Zero-overhead persistent sets:** Reuse the battle-tested `BTreeMap` and `HashMap` implementations with zero duplicated tree/HAMT logic and zero boxed `unit` memory overhead, plus full set algebra (`union`, `intersection`, `difference`, `subset?`, `disjoint?`) and `(ordset ...)` / `(hashset ...)` constructor macros.
- **Compact, mergeable streaming sketches:**
  - **Count-Min Sketch (CMS):** Configurable `(width, depth)` 32-bit saturating counters in flat `bytes`, supporting conservative updates, never-underestimate frequency queries, and associative `cms-merge`.
  - **HyperLogLog++ (HLL++):** Configurable precision `p ∈ [4..16]` (`m = 2^p` registers in `bytes`, default `p = 12` = 4 KiB or `p = 14` = 16 KiB) with linear-counting small-range bias correction, deterministic `hll-merge` (register-wise `max`), and Jaccard overlap estimation via inclusion-exclusion (`|A ∩ B| ≈ |A| + |B| - |A ∪ B|`).
- **Self-contained pure Wilo math:** Because Wasm core / RFC-5 lacks native `log`/`pow`, `std/sketch.wilo` computes `2^-r` via an exact 65-entry constant lookup table and `ln(x)` via a pure-Wilo range-reduced Padé/minimax rational approximation (`< 1e-12` relative error), preserving Wilo's zero-external-dependency invariant.
- **Deterministic SSTable serialization:** Both sketches serialize/deserialize cleanly with CRC32C checksums for SSTable properties blocks.

### Non-Goals
- Exact distinct counting over unbounded streams (use `OrdSet`/`HashSet` when cardinality fits in RAM).
- Thread-safe concurrent sketch aggregation (merge immutable per-shard sketches via `cms-merge` / `hll-merge`).
- Quantile sketches (t-digest / DDSketch / KLL — deferred to a separate metrics RFC).

---

## 2. Motivation for Functional KV, LSM, and MemTable Engines

- **Manifest & compaction sets:** An LSM manifest snapshot tracks live SSTable IDs, pending-deletion file numbers, and active compaction input sets. Persistent `(OrdSet i64)` and `(HashSet i64)` give `O(1)` snapshot cloning and fast `difference` (`old-live \ new-live` = exact set of obsolete files eligible for GC).
- **Compaction overlap estimation without reading data blocks:** Storing a compact 4 KiB `HyperLogLog` (`p = 12`, `~1.6%` std error) in each SSTable's properties block lets the compaction picker estimate distinct keys in `A ∪ B` via `hll-cardinality (hll-merge hll-a hll-b)` and prioritize compactions that reclaim the most duplicate/overwritten keys.
- **Hot-key detection & admission:** A small `CountMinSketch` (e.g., `width = 1024, depth = 4` = 16 KiB) tracks read/write frequency across keys to detect hot spots or feed TinyLFU-style admission policies alongside RFC-68 caches.

---

## 3. Data Representation & WasmGC Layout

### 3.1 Zero-Overhead Persistent Sets

```clojure
;; std/ordset.wilo
(defrecord OrdSet [k]
  [^(BTreeMap k unit) inner])

;; std/hashset.wilo
(defrecord HashSet [k]
  [^(HashMap k unit) inner])
```

- **WasmGC `unit` elision:** During monomorphization (`src/lower/`), every `unit` value field and `(array unit)` element payload is elided by Wilo's compiler:
  - In `HashMap k unit`, `(HashLeaf i64 k unit)` lowers to `(struct (field i64) (field k))` — identical in size to a dedicated hash-set leaf!
  - In `BTreeMap k unit`, leaf value arrays lower to `(struct $arr_unit (field i32))` — zero per-key value storage.

### 3.2 Count-Min Sketch (`std/sketch.wilo`)

```clojure
(deftype SketchError
  (SketchInvalidParams)
  (SketchDimensionMismatch)
  (SketchBadMagic)
  (SketchUnsupportedVersion i32)
  (SketchTruncated)
  (SketchChecksumMismatch))

;; Immutable Count-Min Sketch (row-major depth * width little-endian u32 counters).
(defrecord CountMinSketch
  [^i32 width
   ^i32 depth
   ^i64 seed
   ^i64 total-count
   ^bytes table])          ;; length = width * depth * 4

;; Freeze-on-exit builder for high-throughput single-pass SSTable/stream ingestion.
(defrecord CmsBuilder
  [^i32 width
   ^i32 depth
   ^i64 seed
   ^i64 total-count
   ^bytes-builder buf])
```

- Row `r ∈ 0 ..< depth` hashes 64-bit key hash `h` to column `c = (sketch--fast-range (sketch--mix-row h seed r) width)`.
- Counter updates saturate at `i32::MAX` (`2147483647`) to avoid signed wraparound.
- **Conservative update (`cms-builder-add-conservative`):** Reads the current minimum across all `depth` rows `m`, increments only rows whose counter equals `m` (to `min(i32::MAX, m + delta)`), drastically reducing overestimation error on skewed KV workloads while preserving the never-underestimate invariant.

### 3.3 HyperLogLog++ (`std/sketch.wilo`)

```clojure
;; Immutable HyperLogLog++ sketch (precision p in 4..=16, m = 2^p 1-byte registers).
(defrecord HyperLogLog
  [^i32 precision          ;; p in [4, 16]
   ^i64 seed
   ^bytes registers])      ;; length = (shl 1 p) bytes, each holding rho in 0..=(65 - p)

;; Freeze-on-exit builder for single-pass SSTable flush cardinality tracking.
(defrecord HllBuilder
  [^i32 precision
   ^i64 seed
   ^bytes-builder buf])
```

- Given 64-bit hash `h = (xxh64-view key seed)`:
  - Register index `idx = (shr-u h (- 64 p))` (top `p` bits, `0 <= idx < m`).
  - Remaining `64 - p` bits `w = (shl h p)`: leading zeros `rho = (+ (clz w) 1)` clamped to `(- 65 p)` (if `w == 0`, `rho = (- 65 p)`).
  - Update register: `reg[idx] = (max reg[idx] rho)`.
- **Cardinality estimation (`hll-cardinality`):**
  1. Compute raw harmonic sum `Z = Σ_{j=0}^{m-1} POW2_NEG[reg[j]]` and count `V` of zero registers.
  2. Raw estimate `E = alpha(m) * m^2 / Z`, where `alpha(16) = 0.673`, `alpha(32) = 0.697`, `alpha(64) = 0.709`, and `alpha(m) = 0.7213 / (1 + 1.079 / m)` for `m >= 128`.
  3. **Small-range correction (Linear Counting):** If `E <= 2.5 * m` and `V > 0`, return `m * sketch--ln(m / V)` (using empirical HLL++ bias table for `E <= 5 * m` when `p >= 10`).
  4. **Large-range:** With 64-bit hashes (HLL++), 32-bit hash-collision correction is unnecessary up to `> 10^15` keys.

---

## 4. Public API & Type Signatures

Internal helpers use `ordset--*`, `hashset--*`, and `sketch--*`. Constructor macros `(ordset x1 x2 ...)` and `(hashset x1 x2 ...)` mirror `(ordmap ...)` and `(hashmap ...)`.

### 4.1 `std/ordset.wilo` & `std/hashset.wilo`

| Function | Signature (OrdSet; HashSet replaces `Ord`→`Hash`, `ordset`→`hashset`) | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `ordset-empty` | `forall k. (fn [] (OrdSet k))` | `O(1)` | Empty persistent set |
| `ordset-len` / `ordset-empty?` | `forall k. (fn [(OrdSet k)] i64 / bool)` | `O(1)` | Element count / emptiness |
| `ordset-contains?` | `forall (k: Ord). (fn [(OrdSet k) k] bool)` | `O(log n)` / `O(log₃₂ n)` | Membership test |
| `ordset-insert` | `forall (k: Ord). (fn [(OrdSet k) k] (OrdSet k))` | `O(log n)` / `O(log₃₂ n)` | Inserts element persistently |
| `ordset-remove` | `forall (k: Ord). (fn [(OrdSet k) k] (OrdSet k))` | `O(log n)` / `O(log₃₂ n)` | Removes element if present |
| `ordset-union` | `forall (k: Ord). (fn [(OrdSet k) (OrdSet k)] (OrdSet k))` | `O(m + n)` | Set union `A ∪ B` |
| `ordset-intersection` | `forall (k: Ord). (fn [(OrdSet k) (OrdSet k)] (OrdSet k))` | `O(min(m,n) log max)` | Set intersection `A ∩ B` |
| `ordset-difference` | `forall (k: Ord). (fn [(OrdSet k) (OrdSet k)] (OrdSet k))` | `O(m + n)` | Set difference `A \ B` |
| `ordset-subset?` | `forall (k: Ord). (fn [(OrdSet k) (OrdSet k)] bool)` | `O(m log n)` | `true` iff `A ⊆ B` |
| `ordset-min` / `ordset-max` | `forall k. (fn [(OrdSet k)] (Option k))` | `O(log n)` | (`OrdSet` only) Minimum / maximum key |
| `ordset-fold` / `ordset-to-array` | `forall k a. (fn [(fn [a k] a) a (OrdSet k)] a)` | `O(n)` | Fold / materialize (`OrdSet` in sorted order) |

### 4.2 `std/sketch.wilo`

| Function | Signature | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `cms-builder-new` | `(fn [i32 i32 i64] (Result CmsBuilder SketchError))` | `O(w * d)` | Allocates zeroed CMS builder `(width, depth, seed)` |
| `cms-builder-add-hash` | `(fn [CmsBuilder i64 i32] CmsBuilder)` | `O(d)` | Adds `delta >= 0` to `depth` counters (standard update) |
| `cms-builder-add-conservative` | `(fn [CmsBuilder i64 i32] CmsBuilder)` | `O(d)` | Conservative update minimizing overestimation |
| `cms-builder-add-view` | `(fn [CmsBuilder BytesView i32] CmsBuilder)` | `O(L + d)` | Hashes `BytesView` and adds `delta` |
| `cms-builder-freeze` | `(fn [CmsBuilder] CountMinSketch)` | `O(1)` | Zero-copy freezes into immutable `CountMinSketch` |
| `cms-estimate-hash` | `(fn [CountMinSketch i64] i32)` | `O(d)` | Returns minimum counter across `depth` rows |
| `cms-estimate-view` | `(fn [CountMinSketch BytesView] i32)` | `O(L + d)` | Hashes `BytesView` and estimates frequency |
| `cms-merge` | `(fn [CountMinSketch CountMinSketch] (Result CountMinSketch SketchError))` | `O(w * d)` | Elementwise saturating sum of compatible sketches |
| `cms-encode` / `cms-decode` | `(fn [CountMinSketch] bytes)` / `(fn [BytesView] (Result CountMinSketch SketchError))` | `O(w * d)` | Deterministic wire format + CRC32C |
| `hll-builder-new` | `(fn [i32 i64] (Result HllBuilder SketchError))` | `O(2^p)` | Allocates zeroed HLL++ builder (`p ∈ [4..16]`, `seed`) |
| `hll-builder-add-hash` | `(fn [HllBuilder i64] HllBuilder)` | `O(1)` | Updates register `idx` with `max(old, rho)` |
| `hll-builder-add-view` | `(fn [HllBuilder BytesView] HllBuilder)` | `O(L)` | Hashes `BytesView` and updates register |
| `hll-builder-freeze` | `(fn [HllBuilder] HyperLogLog)` | `O(1)` | Zero-copy freezes into immutable `HyperLogLog` |
| `hll-merge` | `(fn [HyperLogLog HyperLogLog] (Result HyperLogLog SketchError))` | `O(2^p)` | Pure register-wise `max` merge of compatible HLLs |
| `hll-cardinality` | `(fn [HyperLogLog] f64)` | `O(2^p)` | Bias-corrected HLL++ distinct count estimate |
| `hll-overlap-estimate` | `(fn [HyperLogLog HyperLogLog] (Result f64 SketchError))` | `O(2^p)` | Inclusion-exclusion `max(0.0, |A| + |B| - |A ∪ B|)` |
| `hll-encode` / `hll-decode` | `(fn [HyperLogLog] bytes)` / `(fn [BytesView] (Result HyperLogLog SketchError))` | `O(2^p)` | Deterministic wire format + CRC32C |

---

## 5. Complexity & Pure-Functional Invariants

1. **CMS Monotonicity & Never-Underestimate:** For every key `x`, `cms-estimate(x) >= true_freq(x)` (up to `i32::MAX` saturation), and `cms-merge` is associative and commutative.
2. **HLL++ Semilattice Laws:** `hll-merge` forms a bounded join-semilattice: associative, commutative, and idempotent (`(hll-merge a a) == a`), so merging SSTable sketches in any compaction order yields bit-identical registers.
3. **HLL++ Accuracy Bound:** Standard error is `≈ 1.04 / sqrt(2^p)` (`~1.63%` at `p = 12` using 4 KiB; `~0.81%` at `p = 14` using 16 KiB).
4. **Pure Set Persistence:** `OrdSet` and `HashSet` inherit full structural sharing from `BTreeMap` and `HashMap` with zero `unit` allocation overhead.

---

## 6. Example Usage

```clojure
;; Estimate duplicate overlap between two SSTables and compute obsolete file set.
(defn score-compaction [^HyperLogLog hll-a ^HyperLogLog hll-b
                        ^(OrdSet i64) live-before ^(OrdSet i64) live-after]
  (let [obsolete (ordset-difference live-before live-after)]
    (match (hll-overlap-estimate hll-a hll-b)
      [(Ok overlap) (tuple overlap (ordset-len obsolete))]
      [(Err _) (unreachable)])))
```

---

## 7. Testing & Verification Plan

1. **Set algebra & unit-elision tests (`tests/sets.rs`):** Verify `OrdSet` and `HashSet` CRUD, `union`/`intersection`/`difference`/`subset?`, macro expansion, snapshot persistence, and inspect emitted WAT to confirm `unit` fields are elided.
2. **CMS accuracy tests (`tests/sketch.rs`):** Stream 50,000 Zipfian keys; assert `cms-estimate >= true_freq` for every key, conservative update error `<=` standard update error, and `cms-merge(A, B)` equals single-pass CMS over `A ++ B`.
3. **HLL++ accuracy & semilattice tests (`tests/sketch.rs`):** Test cardinalities `{0, 1, 10, 100, 1_000, 50_000, 500_000}` at `p = 10, 12, 14`; verify relative error within `3 * 1.04 / sqrt(2^p)`, exact semilattice laws (`merge(A, A) == A`, commutativity, associativity), and `sketch--ln` precision across `(0, 10^6]`.
4. **Wire round-trip tests:** Verify `encode -> decode` and CRC32C/dimension mismatch error handling for both CMS and HLL++.
5. **Benchmark:** `bench/micro_tests/sketch_ingest.wilo` benchmarking HLL++ and CMS ingestion of 500k keys.
