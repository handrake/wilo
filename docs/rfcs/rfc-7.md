# RFC-7: `Result` (`std/result.wilo`) and Persistent `OrdMap` (`std/ordmap.wilo`)

- **Status:** Implemented
- **Date:** 2026-12-18
- **Depends on:** RFC-2 (`docs/rfcs/rfc-2.md`), RFC-3 (`docs/rfcs/rfc-3.md`), RFC-4 (`docs/rfcs/rfc-4.md`), RFC-6 (`docs/rfcs/rfc-6.md`)
- **Target:** Pure-Wilo `std/` modules consumed via existing multi-file CLI compilation (zero compiler changes)

---

## 1. Summary

Following RFC-6 (`Option`, `Vec`, and `unreachable`), RFC-7 adds the two next foundational pure-Wilo standard library modules with **no changes to `src/`**:

1. **`std/result.wilo`:** `(deftype Result [ok err] (Ok ok) (Err err))` and core error-handling combinators, preparing a uniform error convention for user code and upcoming I/O modules (RFC-9).
2. **`std/ordmap.wilo`:** A persistent, strictly balanced **AVL-tree ordered map** (`(OrdMap k v)`) keyed by any type satisfying Wilo's built-in `Ord` constraint (`i32`, `i64`, `f32`, `f64`, `char`, `str`, and `bytes` once RFC-8 lands), with `O(1)` length, `O(log n)` lookup/insert/remove/min/max, in-order folds, range scans, and an `(ordmap k1 v1 ...)` constructor macro.

### Goals (Milestone 7)
- Zero compiler changes: reuse existing ADTs, records, `Ord` comparisons (`<`, `=`, `>`), `defmacro`, and `std/option.wilo`.
- Follow RFC-6's multi-file CLI convention (`wilo run std/option.wilo std/result.wilo std/ordmap.wilo app.wilo`) and dead-definition pruning (unused helpers emit zero WAT).
- Support explicit, recoverable errors via `Result` without traps or exceptions.
- Provide persistent `(OrdMap k v)` with structural sharing and **free `O(1)` snapshots** (suitable for MVCC memtables, sorted indexes, and general ordered dictionaries).
- Support **any** value type `v` (including closures, nested collections, and zero-sized `unit`) without extra constraints.
- Provide range iteration (`ordmap-fold-range`) in strict ascending key order without materializing intermediate arrays.

### Non-Goals (Deferred to Future RFCs)
- A `?` early-return / `try` operator or syntactic sugar for `Result` propagation.
- User-defined comparator-parameterized maps (`OrdMapBy`) or composite tuple/record `Ord` derivation (callers can encode composite keys into `bytes` via RFC-8 or introduce `OrdMapBy` later).
- Hash-based collections (`HashMap`, `HashSet`) or persistent B-tree maps with larger branching factor (may be added later if cache locality motivates a higher-fanout tree).
- A module/import system or `defn-` visibility modifiers.

---

## 2. Layout & Namespace Conventions

Both files live under `std/` and are loaded dependency-first alongside `std/option.wilo`:

```sh
wilo run std/option.wilo std/result.wilo std/ordmap.wilo app.wilo
```

- `std/result.wilo` depends on `std/option.wilo` (for `result-ok` and `result-err`).
- `std/ordmap.wilo` depends on `std/option.wilo` (for `ordmap-get`, `ordmap-min`, `ordmap-max`, and optional bounds in `ordmap-fold-range`).
- Internal helpers in `std/ordmap.wilo` use the double-hyphen prefix `ordmap--*`; `OrdNode`, `OrdEmpty`, and `OrdBranch` are internal representation types and must not be constructed or matched by callers.
- Public functions destructure `OrdMap` via `match` rather than unqualified `(get m field)` so user records sharing field names (`len`, `root`) never trigger field-inference ambiguity.

---

## 3. `std/result.wilo` Surface

```clojure
(deftype Result [ok err]
  (Ok ok)
  (Err err))
```

| Function | Polymorphic Type | Semantics |
| :--- | :--- | :--- |
| `result-ok?` | `forall o e. (fn [(Result o e)] bool)` | Returns `true` for `(Ok _)`, `false` for `(Err _)` |
| `result-err?` | `forall o e. (fn [(Result o e)] bool)` | Returns `true` for `(Err _)`, `false` for `(Ok _)` |
| `result-unwrap-or` | `forall o e. (fn [(Result o e) o] o)` | Returns `x` for `(Ok x)`, otherwise eagerly evaluated `default` |
| `result-map` | `forall o a e. (fn [(fn [o] a) (Result o e)] (Result a e))` | Returns `(Ok (f x))` for `(Ok x)`, otherwise `(Err e)` unchanged |
| `result-map-err` | `forall o e b. (fn [(fn [e] b) (Result o e)] (Result o b))` | Returns `(Err (f e))` for `(Err e)`, otherwise `(Ok x)` unchanged |
| `result-and-then` | `forall o a e. (fn [(fn [o] (Result a e)) (Result o e)] (Result a e))` | Returns `(f x)` for `(Ok x)` (in tail position), otherwise `(Err e)` |
| `result-ok` | `forall o e. (fn [(Result o e)] (Option o))` | Converts `(Ok x)` to `(Some x)` and `(Err _)` to `(None)` |
| `result-err` | `forall o e. (fn [(Result o e)] (Option e))` | Converts `(Err e)` to `(Some e)` and `(Ok _)` to `(None)` |

*Argument-order convention:* Matches `std/option.wilo`—inspection/unwrapping/conversion functions take the `Result` first; higher-order combinators (`result-map`, `result-map-err`, `result-and-then`) take `f` first and the `Result` last.

---

## 4. `std/ordmap.wilo` Design & Surface

### 4.1 Representation & Invariants

`OrdMap` uses an **AVL tree** rather than a Red-Black tree because both insertion and deletion stay compact (~25 lines each) in pure Hindley-Milner without double-black sentinel states, while guaranteeing stricter height (`h <= 1.44 * log₂(n + 2)`).

```clojure
;; Internal tree node (do not construct or match directly).
(deftype OrdNode [k v]
  (OrdEmpty)
  (OrdBranch i64 k v (OrdNode k v) (OrdNode k v))) ;; height, key, val, left, right

(defrecord OrdMap [k v]
  [^i64 len
   ^(OrdNode k v) root])
```

Invariants:
1. **BST ordering:** For every `(OrdBranch _ k _ l r)`, all keys in `l` satisfy `(< lk k)` and all keys in `r` satisfy `(< k rk)`. Keys are unique.
   - *Floating-point caveat:* Per IEEE-754, `NaN` violates strict weak ordering; inserting `NaN` keys into `(OrdMap f32 v)` or `(OrdMap f64 v)` yields unspecified behavior.
2. **Height:** `(ordmap--height (OrdEmpty)) == 0`. Every `OrdBranch` stores `h == (+ 1 (max (height l) (height r)))`.
3. **AVL balance:** Every `OrdBranch` satisfies `|(- (height l) (height r))| <= 1`.
4. **Exact length:** `len` equals the exact number of `OrdBranch` nodes in `root` (`ordmap-set` increments `len` only on fresh key insertion; `ordmap-remove` decrements `len` only when the key was present).

### 4.2 Core Algorithms
- **Rebalancing (`ordmap--balance k v l r`):** Computes `bf = (- (height l) (height r))`.
  - If `bf > 1`: performs single right rotation (or left-right rotation when `l` is right-heavy).
  - If `bf < -1`: performs single left rotation (or right-left rotation when `r` is left-heavy).
  - Otherwise constructs `(OrdBranch (+ 1 (max hl hr)) k v l r)`.
- **Lookup (`ordmap-get`, `ordmap-contains?`):** Tail-recursive BST descent (direct `return_call`, zero allocations).
- **Insert/Update (`ordmap-set`):** Internal helper `ordmap--insert` returns `(tuple (OrdNode k v) bool)` where the boolean indicates whether a new key was inserted (avoiding a separate membership lookup to maintain `len`). When `(= key k)`, replaces the value in place in the new path-copied node without rebalancing.
- **Delete (`ordmap-remove`):** Internal helper `ordmap--remove` returns `(tuple (OrdNode k v) bool)` indicating whether a key was removed. When deleting a node with two non-empty children, extracts the minimum entry `(k_min, v_min)` from the right subtree via `ordmap--pop-min` (calling `(unreachable)` on the impossible `(OrdEmpty)` case) and rebalances on unwind.
- **Range fold (`ordmap-fold-range f init m lo hi`):** Both `lo` and `hi` are `(Option k)` where `(None)` means unbounded and `(Some bound)` is **inclusive** (`lo <= k <= hi`). Prunes subtrees outside `[lo, hi]` so scanning `k` matching entries takes `O(log n + k)` time and calls `(f acc key val)` in strictly ascending key order.
- **In-order fold (`ordmap-fold`):** Traverses left → `(f acc k v)` → right in `O(n)` time.
- **Value mapping (`ordmap-map-values`):** Preserves exact tree shape, heights, and `len` while evaluating `(f k v)` in strictly ascending key order (left → current → right).

### 4.3 Public API

#### Constructor Macro
```clojure
(defmacro ordmap--from
  ([acc] acc)
  ([acc k v rest ...] (ordmap--from (ordmap-set acc k v) rest ...)))

(defmacro ordmap [args ...]
  (ordmap--from (ordmap-empty) args ...))
```
- Evaluates key/value pairs left-to-right; duplicate keys overwrite earlier entries (last wins).
- Odd argument counts (e.g., `(ordmap "a" 1 "b")`) are rejected at macro-expansion time.

#### Functions
*(All functions except `ordmap-empty`, `ordmap-len`, `ordmap-empty?`, `ordmap-fold`, and `ordmap-map-values` that compare keys constrain `k : Ord`.)*

| Function | Polymorphic Type | Time Complexity | Semantics |
| :--- | :--- | :--- | :--- |
| `ordmap-empty` | `forall k v. (fn [] (OrdMap k v))` | `O(1)` | Returns an empty `OrdMap` |
| `ordmap-len` | `forall k v. (fn [(OrdMap k v)] i64)` | `O(1)` | Returns number of entries |
| `ordmap-empty?` | `forall k v. (fn [(OrdMap k v)] bool)` | `O(1)` | Returns `true` iff `len == 0` |
| `ordmap-get` | `forall (k: Ord) v. (fn [(OrdMap k v) k] (Option v))` | `O(log n)` | `(Some val)` for `k`, or `(None)` |
| `ordmap-contains?` | `forall (k: Ord) v. (fn [(OrdMap k v) k] bool)` | `O(log n)` | `true` iff `k` is present |
| `ordmap-set` | `forall (k: Ord) v. (fn [(OrdMap k v) k v] (OrdMap k v))` | `O(log n)` | Inserts or overwrites `k -> v` |
| `ordmap-remove` | `forall (k: Ord) v. (fn [(OrdMap k v) k] (OrdMap k v))` | `O(log n)` | Removes `k` if present (no-op otherwise) |
| `ordmap-min` | `forall k v. (fn [(OrdMap k v)] (Option (tuple k v)))` | `O(log n)` | Smallest `(k, v)` entry, or `(None)` |
| `ordmap-max` | `forall k v. (fn [(OrdMap k v)] (Option (tuple k v)))` | `O(log n)` | Largest `(k, v)` entry, or `(None)` |
| `ordmap-fold` | `forall k v a. (fn [(fn [a k v] a) a (OrdMap k v)] a)` | `O(n)` | Ascending in-order fold `f(acc, k, v)` |
| `ordmap-fold-range` | `forall (k: Ord) v a. (fn [(fn [a k v] a) a (OrdMap k v) (Option k) (Option k)] a)` | `O(log n + r)` | Ascending fold over inclusive `[lo, hi]` (`None` = unbounded) |
| `ordmap-map-values` | `forall k v w. (fn [(fn [k v] w) (OrdMap k v)] (OrdMap k w))` | `O(n)` | Transforms values in ascending key order |
| `ordmap-from-array` | `forall (k: Ord) v. (fn [(array (tuple k v))] (OrdMap k v))` | `O(n log n)` | Builds an `OrdMap` left-to-right (last duplicate wins) |
| `ordmap-to-array` | `forall k v. (fn [(OrdMap k v)] (array (tuple k v)))` | `O(n log n)` | Materializes sorted `(k, v)` array |

*Note on `ordmap-to-array`:* `std/ordmap.wilo` does not depend on `std/vec.wilo`. Divide-and-conquer `array-concat` over the balanced AVL tree (`(array-concat (array-concat left (array (tuple k v))) right)`) avoids `O(n²)` repeated `array-push` copies and achieves `O(n log n)`.

---

## 5. End-to-End Example

```clojure
;; Run with: wilo run std/option.wilo std/result.wilo std/ordmap.wilo examples/ordmap.wilo

(defn parse-port [^str name]
  (if (= name "http")
    (Ok 80)
    (Err (str-concat "unknown service: " name))))

(defn main []
  (assert (= (result-unwrap-or (result-map (fn [p] (+ p 8000)) (parse-port "http")) 0) 8080))
  (assert (result-err? (parse-port "ftp")))
  (let [m0 (ordmap "b" 2 "a" 1 "d" 4 "c" 3)
        m1 (ordmap-set m0 "b" 20)
        m2 (ordmap-remove m1 "c")
        range-sum (ordmap-fold-range (fn [acc _ v] (+ acc v)) 0 m0 (Some "b") (Some "d"))]
    ;; Persistent snapshot m0 is untouched
    (assert (= (option-unwrap-or (ordmap-get m0 "b") -1) 2))
    (assert (= (option-unwrap-or (ordmap-get m1 "b") -1) 20))
    (assert (= (ordmap-len m2) 3))
    (assert (not (ordmap-contains? m2 "c")))
    ;; "b"(2) + "c"(3) + "d"(4) = 9
    (assert (= range-sum 9))
    (println "RFC7_OK")))
```

---

## 6. Verification Strategy

1. **`std/result.wilo` tests (`tests/collections.rs`):** All 8 functions with primitive, `str`, and `unit` payloads, including eager `default` evaluation in `result-unwrap-or` and `Option` conversions.
2. **`std/ordmap.wilo` tests (`tests/collections.rs`):**
   - Empty map, single insert/overwrite/remove, removing missing keys, `ordmap-min`/`ordmap-max`.
   - All 4 AVL rotation cases (LL, RR, LR, RL) on both insert and delete.
   - Ascending, descending, and pseudo-random sequences (e.g., `n = 1..500`), asserting exact `len`, sorted in-order traversal, and AVL balance invariants.
   - Persistence: modifying and deleting from derived maps leaves earlier snapshots unchanged.
   - `ordmap-fold-range` with all 4 bound combinations (`(None, None)`, `(Some, None)`, `(None, Some)`, `(Some, Some)`), empty ranges, and inverted ranges (`lo > hi`).
   - Polymorphism: `i64`, `str`, `char` keys; `unit`, closure, and nested `OrdMap` values; ascending side-effect order in `ordmap-fold` and `ordmap-map-values`; user record with `len`/`root` fields causing no ambiguity.
   - `ordmap` macro (empty, duplicate last-wins, odd-arity expansion error) and `expand_sources_to_source` round-trip.
3. **Example & benchmark:** `examples/ordmap.wilo` printing `RFC7_OK`, and `bench/micro_tests/ordmap_ops.wilo` (using `;; depends: std/option.wilo std/ordmap.wilo`) passing `python3 bench/bench.py --smoke`.
