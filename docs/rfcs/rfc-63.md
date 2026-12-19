# RFC-63: Persistent 2-3 Finger Tree (`std/fingertree.wilo`) for Deques, Weighted Sequences, and Interval Catalogs

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-2 (`docs/rfcs/rfc-2.md`), RFC-6 (`docs/rfcs/rfc-6.md`), RFC-59 (`docs/rfcs/rfc-59.md`)
- **Target:** Pure-Wilo monoid-measured persistent 2-3 Finger Tree (`std/fingertree.wilo`) compiled without polymorphic recursion, powering O(1) deques, byte-weighted queues, L1+ SSTable catalogs, and interval trees

---

## 1. Summary

Storage engines require ordered metadata structures beyond key-value maps: double-ended flush queues, byte-budgeted write buffers, non-overlapping L1..Ln SSTable file lists supporting `O(log n)` key routing and compaction splicing, and overlapping L0/lock interval catalogs.

RFC-63 introduces **`std/fingertree.wilo`**, a purely functional **2-3 Finger Tree** (`(FingerTree m a)`) parameterized by an explicit monoidal measure record `(MonoidMeasure m a)`. Crucially, because Wilo compiles via **monomorphization without polymorphic recursion**, `std/fingertree.wilo` uses a **regular** tagged node representation (`FtElem m a`) that preserves every Hinze-Paterson asymptotic bound—`O(1)` amortized push/pop at both ends and `O(log n)` `split`/`concat` by any monotonic predicate—while compiling cleanly into a single WasmGC `rec` group with zero compiler changes.

### Goals
- Implement a general monoid-measured persistent 2-3 Finger Tree (`(FingerTree m a)`) in pure Wilo with zero compiler modifications.
- Avoid non-regular / polymorphic recursion (`FingerTree m (Node m a)`) so full monomorphization always terminates in `O(1)` type instantiations per `(m, a)` pair.
- Provide `O(1)` amortized `ft-push-front`, `ft-push-back`, `ft-pop-front`, `ft-pop-back`, and `O(log n)` `ft-concat`, `ft-split`, and `ft-search`.
- Ship four ready-to-use storage specializations built on `FingerTree`:
  1. **`Deque a`** (size monoid) — persistent double-ended queue with `O(log n)` random indexing/splicing,
  2. **`WeightedSeq a`** (`(count, total_bytes)` monoid) — byte-weighted write & flush queues,
  3. **`KeyCatalog k a`** (`max_key` monoid) — non-overlapping L1+ SSTable catalogs with `O(log n)` binary search & compaction splice, and
  4. **`IntervalCatalog k a`** (`(min_lo, max_hi)` monoid) — overlapping interval queries for L0 SSTables and transaction ranges.

### Non-Goals
- Language-level typeclasses/monoid traits (measures are passed explicitly via `(MonoidMeasure m a)`).
- Lazy spine thunks / worst-case real-time deques (Wilo is strict; `O(1)` amortized bounds apply to linear histories, and `O(log n)` worst-case bounds apply even under heavy branching persistence).
- Replacing `std/vec.wilo` for dense random-access arrays (`Vec` has smaller constant factors for pure index-only workloads).

---

## 2. Motivation for Functional KV / LSM / MemTable

In a purely immutable LSM engine, every compaction or MemTable rotation produces a new immutable **Manifest / Version** snapshot:
- **MemTable flush queue (`WeightedSeq MemTable`):** New frozen MemTables push onto the back and completed flushes pop from the front in `O(1)` amortized time, while the root measure reports total buffered bytes in `O(1)` to drive backpressure.
- **L1..Ln SSTable level catalog (`KeyCatalog bytes SstMeta`):** Each sorted level contains `N` non-overlapping SSTables ordered by `[min_key, max_key]`. Point lookups split/search the `max_key` monoid in `O(log N)` to locate the single SSTable covering `target_key`. When compaction replaces a contiguous slice of input files `[i..j]` with newly written output files, two `ft-split` calls + two `ft-concat` calls build the new level snapshot in `O(log N)` while sharing all untouched files with active reader snapshots.
- **L0 overlapping SSTables (`IntervalCatalog bytes SstMeta`):** Tracking `(min_lo, max_hi)` per subtree lets range scans prune non-overlapping subtrees in `O(k log(N / k))` where `k` is the number of matching files.

---

## 3. Data Representation & WasmGC Layout

### 3.1 Avoiding Polymorphic Recursion in Wilo

In Haskell, Hinze-Paterson finger trees are defined as a nested (non-regular) datatype:
`Deep v (Digit a) (FingerTree v (Node v a)) (Digit a)`.
Under Wilo's Rank-1 HM monomorphizer (no polymorphic recursion), instantiating `(FingerTree m a)` would infinitely generate `(FingerTree m (Node m a))`, `(FingerTree m (Node m (Node m a)))`, and so on.

Instead, `std/fingertree.wilo` unifies leaves and internal 2-3 nodes into a **regular** recursive ADT `FtElem m a`:

```clojure
;; Explicit monoid measure dictionary (no typeclasses needed).
(defrecord MonoidMeasure [m a]
  [^(fn [] m) empty
   ^(fn [a] m) measure
   ^(fn [m m] m) combine])

;; Internal finger tree representation (do not construct or match directly).
(deftype FtElem [m a]
  (FtLeaf a)
  (FtNode2 m (FtElem m a) (FtElem m a))
  (FtNode3 m (FtElem m a) (FtElem m a) (FtElem m a)))

(deftype FtDigit [m a]
  (FtOne   (FtElem m a))
  (FtTwo   (FtElem m a) (FtElem m a))
  (FtThree (FtElem m a) (FtElem m a) (FtElem m a))
  (FtFour  (FtElem m a) (FtElem m a) (FtElem m a) (FtElem m a)))

(deftype FtTree [m a]
  (FtEmpty)
  (FtSingle (FtElem m a))
  (FtDeep m (FtDigit m a) (FtTree m a) (FtDigit m a)))

(defrecord FingerTree [m a]
  [^(MonoidMeasure m a) monoid
   ^(FtTree m a) root])

(defrecord FtSplit [m a]
  [^(FingerTree m a) left
   ^a pivot
   ^(FingerTree m a) right])
```

- **WasmGC layout:** For a given `(m, a)`, Wilo's monomorphizer generates exactly one compact WasmGC `rec` group containing `$FtElem`, `$FtDigit`, and `$FtTree`. Every `FtNode2`/`FtNode3` and `FtDeep` caches its precomputed measure `m` unboxed directly in the struct field, making `ft--measure` `O(1)`.
- **Level invariant:** At tree depth `0` (outermost `FtTree`), digits contain `FtLeaf` elements. At tree depth `d >= 1`, every element in a digit is a balanced 2-3 tree (`FtNode2`/`FtNode3`) of exact height `d`. Thus `ft-pop-front` / `ft-pop-back` always unwrap down to a `(FtLeaf a)` at depth `0` (using `(unreachable)` on structurally impossible variants).

---

## 4. Public API & Type Signatures

### 4.1 Core `FingerTree` API

| Function | Polymorphic Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `ft-empty` | `forall m a. (fn [(MonoidMeasure m a)] (FingerTree m a))` | `O(1)` | Empty tree with given monoid |
| `ft-singleton` | `forall m a. (fn [(MonoidMeasure m a) a] (FingerTree m a))` | `O(1)` | Single-element tree |
| `ft-empty?` | `forall m a. (fn [(FingerTree m a)] bool)` | `O(1)` | `true` iff `FtEmpty` |
| `ft-measure` | `forall m a. (fn [(FingerTree m a)] m)` | `O(1)` | Cached total monoid annotation |
| `ft-push-front` | `forall m a. (fn [(FingerTree m a) a] (FingerTree m a))` | `O(1)` amort. | Prepends `x` to front |
| `ft-push-back` | `forall m a. (fn [(FingerTree m a) a] (FingerTree m a))` | `O(1)` amort. | Appends `x` to back |
| `ft-peek-front` | `forall m a. (fn [(FingerTree m a)] (Option a))` | `O(1)` | First element without removing |
| `ft-peek-back` | `forall m a. (fn [(FingerTree m a)] (Option a))` | `O(1)` | Last element without removing |
| `ft-pop-front` | `forall m a. (fn [(FingerTree m a)] (Option (tuple a (FingerTree m a))))` | `O(1)` amort. | Removes & returns `(front, rest)` |
| `ft-pop-back` | `forall m a. (fn [(FingerTree m a)] (Option (tuple (FingerTree m a) a)))` | `O(1)` amort. | Removes & returns `(init, back)` |
| `ft-concat` | `forall m a. (fn [(FingerTree m a) (FingerTree m a)] (FingerTree m a))` | `O(log min(n, k))` | Concatenates two trees sharing same monoid |
| `ft-split` | `forall m a. (fn [(fn [m] bool) (FingerTree m a)] (Option (FtSplit m a)))` | `O(log n)` | Splits at first element where monotonic `pred(prefix)` turns `true` |
| `ft-take-until` | `forall m a. (fn [(fn [m] bool) (FingerTree m a)] (FingerTree m a))` | `O(log n)` | Prefix strictly before `pred` becomes `true` |
| `ft-drop-until` | `forall m a. (fn [(fn [m] bool) (FingerTree m a)] (FingerTree m a))` | `O(log n)` | Suffix starting where `pred` becomes `true` |
| `ft-fold-left` | `forall m a b. (fn [(fn [b a] b) b (FingerTree m a)] b)` | `O(n)` | Left-to-right fold |
| `ft-fold-right` | `forall m a b. (fn [(fn [a b] b) b (FingerTree m a)] b)` | `O(n)` | Right-to-left fold |
| `ft-to-stream` | `forall m a. (fn [(FingerTree m a)] (Stream a))` | `O(1)` setup | Lazy RFC-59 left-to-right `(Stream a)` |

### 4.2 Storage Specializations

1. **Persistent Deque (`m = i64` count):**
   - `deque-empty : forall a. (fn [] (FingerTree i64 a))`
   - `deque-len : forall a. (fn [(FingerTree i64 a)] i64)` (`O(1)` via `ft-measure`)
   - `deque-get : forall a. (fn [(FingerTree i64 a) i64] (Option a))` (`O(log n)` via `ft-split (fn [c] (> c idx))`)
   - `deque-split-at : forall a. (fn [(FingerTree i64 a) i64] (tuple (FingerTree i64 a) (FingerTree i64 a)))`
2. **Byte-Weighted Write/Flush Queue (`m = (tuple i64 i64)` = `(count, bytes)`):**
   - `weighted-seq-empty : forall a. (fn [(fn [a] i64)] (FingerTree (tuple i64 i64) a))`
   - `weighted-seq-bytes : forall a. (fn [(FingerTree (tuple i64 i64) a)] i64)` (`O(1)`)
   - `weighted-seq-split-bytes : forall a. (fn [(FingerTree (tuple i64 i64) a) i64] (tuple (FingerTree (tuple i64 i64) a) (FingerTree (tuple i64 i64) a)))`
3. **Non-Overlapping L1+ SSTable Catalog (`m = (Option k)` rightmost `max_key`):**
   - `key-catalog-empty : forall (k: Ord) a. (fn [(fn [a] k)] (FingerTree (Option k) a))`
   - `key-catalog-find-ge : forall (k: Ord) a. (fn [(FingerTree (Option k) a) k] (Option a))` (`O(log n)`: finds first entry with `max_key >= target`)
   - `key-catalog-splice : forall (k: Ord) a. (fn [(FingerTree (Option k) a) k k (FingerTree (Option k) a)] (FingerTree (Option k) a))` (`O(log n)`: replaces entries overlapping `[lo, hi]` with replacement tree)
4. **Interval Catalog (`m = (Option (tuple k k))` = `(min_lo, max_hi)`):**
   - `interval-catalog-empty : forall (k: Ord) a. (fn [(fn [a] (tuple k k))] (FingerTree (Option (tuple k k)) a))`
   - `interval-catalog-query-overlap : forall (k: Ord) a. (fn [(FingerTree (Option (tuple k k)) a) k k] (Stream a))` (lazy stream of all entries overlapping `[q_lo, q_hi]`)

*Namespace conventions:* Internal helpers use `ft--*`; public functions destructure `FingerTree`, `MonoidMeasure`, and `FtSplit` via `match` to prevent field-name ambiguity.

---

## 5. Complexity & Pure-Functional Invariants

1. **Monoid laws (caller contract):** `combine(empty(), x) == x`, `combine(x, empty()) == x`, and `combine(combine(x, y), z) == combine(x, combine(y, z))`.
2. **Monotonicity (for `ft-split`):** `pred` must be monotonic: if `pred(m1)` is `true`, then `pred(combine(m1, m2))` is `true`, and `pred(empty())` is `false`.
3. **Cached measure coherence:** Every `FtDeep` and `FtNode2`/`FtNode3` stores the exact monoid reduction of its subtree; `ft-measure` runs in `O(1)` without descending.
4. **Pure persistence:** Every push, pop, concat, and split allocates only `O(1)` amortized / `O(log n)` worst-case spine nodes along the touched boundary, leaving prior tree versions intact (`O(1)` snapshots).

---

## 6. Example Usage

```clojure
;; Run with: wilo run std/option.wilo std/stream.wilo std/fingertree.wilo examples/fingertree.wilo

(defrecord SstMeta [^i64 file-id ^str min-key ^str max-key ^i64 size-bytes])

(defn sst-max [^SstMeta s] -> str (match s [(SstMeta _ _ mx _) mx]))

(defn main []
  ;; Non-overlapping L1 SSTable catalog with O(log n) lookup and compaction splice
  (let [c0 (key-catalog-empty sst-max)
        c1 (ft-push-back (ft-push-back (ft-push-back c0
              (SstMeta 1 "a" "f" 4096))
              (SstMeta 2 "g" "m" 4096))
              (SstMeta 3 "n" "z" 4096))
        hit (key-catalog-find-ge c1 "k")
        ;; Compaction replaces files covering ["g", "z"] with a single merged file 4
        c2 (key-catalog-splice c1 "g" "z"
              (ft-singleton (match c1 [(FingerTree mon _) mon])
                            (SstMeta 4 "g" "z" 6144)))]
    (assert (= (option-map (fn [s] (match s [(SstMeta id _ _ _) id])) hit) (Some 2)))
    ;; Snapshot c1 still sees file 2 for "k", while c2 routes "k" to file 4
    (assert (= (option-map (fn [s] (match s [(SstMeta id _ _ _) id])) (key-catalog-find-ge c1 "k")) (Some 2)))
    (assert (= (option-map (fn [s] (match s [(SstMeta id _ _ _) id])) (key-catalog-find-ge c2 "k")) (Some 4)))
    (println "RFC63_OK")))
```

---

## 7. Testing & Verification Plan

1. **Deque & structural depth tests (`tests/storage_fingertree.rs`):**
   - Push/pop interleaved on front and back (`n = 0..2000`), verifying exact sequence equality against a reference array, `deque-len`, `deque-get`, and white-box verification of the uniform depth invariant for `FtElem`.
   - Persistence checks: branch 20 derived deques from a shared `d0` and assert `d0` is unchanged.
2. **Concat & split exhaustive tests:** Test `ft-concat` across all `(size_left, size_right)` pairs in `0..40 × 0..40` and `ft-split` at every index `0..n-1` including boundary/empty splits.
3. **Storage specialization tests:**
   - `WeightedSeq`: byte threshold splits and running totals.
   - `KeyCatalog`: L1 lookup hits, gaps between files, out-of-range keys, and `key-catalog-splice` compaction replacement.
   - `IntervalCatalog`: overlapping and disjoint `[lo, hi]` queries verified against brute-force linear filter.
4. **Monomorphization verification:** Compile a program instantiating all 4 specializations in one module and confirm finite WasmGC `rec` group emission and zero compiler warnings.
