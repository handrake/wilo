# RFC-45: Formally Verified Persistent AVL Tree (`std/ordmap.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-7 (`docs/rfcs/rfc-7.md`), RFC-17 (`docs/rfcs/rfc-17.md`), RFC-29 (`docs/rfcs/rfc-29.md`), RFC-32 (`docs/rfcs/rfc-32.md`), RFC-37 (`docs/rfcs/rfc-37.md`), RFC-41 (`docs/rfcs/rfc-41.md`), RFC-43 (`docs/rfcs/rfc-43.md`)
- **Target:** Complete formal verification of Wilo's persistent AVL-tree ordered map (`std/ordmap.wilo`), proving BST ordering, AVL balance, height/size accuracy, rotation soundness, `unreachable` impossibility, termination, `(Map k v)` refinement, and strictly sorted traversals

---

## 1. Summary

Wilo's `std/ordmap.wilo` (RFC-7) implements a persistent AVL tree (`OrdMap` and `OrdNode`) supporting `O(log n)` lookup, insert, delete, min/max queries, and range-pruned ordered folds. Correctness hinges on maintaining four tightly coupled invariants simultaneously across single/double rotations (`LL`, `RR`, `LR`, `RL`) and two-child deletion via minimum-successor extraction (`ordmap--pop-min`): strict BST ordering, exact cached node heights, AVL balance (`-1 <= bf <= 1`), and exact element count (`len`). It also relies on **five `(unreachable)` branches** asserting that unbalanced subtrees and successor targets are never `OrdEmpty`.

RFC-45 specifies the full formal verification of `std/ordmap.wilo`:
1. Requiring RFC-41's strict total-order law on keys (explicitly guarding against `NaN` for `f32`/`f64` keys).
2. Formalizing the `OrdNode` and `OrdMap` invariants (BST order, cached height accuracy, AVL balance factor `[-1, 1]`, Fibonacci height bound against `i64` overflow, and exact `len`).
3. Mapping `(OrdMap k v)` to `(Map k v)` via `defmodel` and to its strictly sorted entry sequence via `ordmap--inorder-seq`.
4. Verifying all four rotation cases in `ordmap--balance`, successor extraction in `ordmap--pop-min`, all five `(unreachable)` sites, termination, range-pruning soundness in `ordmap-fold-range`, and sorted-key output of `ordmap-fold` and `ordmap-to-array`.

All contracts, invariants, and proof lemmas erase completely during normal `wilo build` / `wilo run` with zero runtime overhead.

### Goals (Milestone 45)
- Guard `Ord` keys with RFC-41's `(valid-ord? k)` so polymorphic proofs are sound for `f32`/`f64` while imposing zero burden on integer/`char`/`str`/`bytes` callers.
- Prove BST ordering, cached height accuracy, AVL balance `[-1, 1]`, Fibonacci height bounds, exact `len`, rotation soundness (`LL`/`RR`/`LR`/`RL`), and impossibility of all 5 `(unreachable)` branches in `std/ordmap.wilo`.
- Prove `(Map k v)` refinement and strictly sorted key ordering for `ordmap-fold`, `ordmap-fold-range`, and `ordmap-to-array`.

### Non-Goals
- Replacing `OrdMap`'s AVL implementation with a B-tree or Red-Black tree.
- Supporting `NaN` float keys inside `OrdMap` (forbidden by `(valid-ord? k)`).
- Verifying non-deterministic iteration order (AVL order is strictly ascending by key).

---

## 2. Exact Representation Invariants

Recall the real types in `std/ordmap.wilo`:

```clojure
(deftype OrdNode [k v]
  (OrdEmpty)
  (OrdBranch i64 k v (OrdNode k v) (OrdNode k v)))

(defrecord OrdMap [k v]
  [^i64 len
   ^(OrdNode k v) root])
```

### 2.1 Total-Order Key Discipline (RFC-41)

`std/ordmap.wilo` constrains keys by `Ord` (`i32`, `i64`, `f32`, `f64`, `char`, `str`, `bytes`). Because IEEE-754 `NaN` violates trichotomy (`(< NaN k)` and `(> NaN k)` are both `false`, causing `ordmap--get` and `ordmap--insert` to misclassify `NaN` as equal to an arbitrary pivot key), RFC-45 attaches RFC-41's `(valid-ord? k)` precondition to keys inserted into or queried in `OrdMap`:
- For `i32`, `i64`, `char`, `str`, and `bytes`, `(valid-ord? k)` simplifies to `true` (zero extra proof obligation).
- For `f32` and `f64`, `(valid-ord? k)` requires `(not (nan? k))` (and equates `-0.0` with `+0.0` per `=`), restoring strict total order (`irreflexive`, `asymmetric`, `transitive`, `trichotomous`).

### 2.2 Structural AVL & BST Invariants (`defspec` and `invariant`)

```clojure
(defspec ordmap--true-height [k v] [node] -> int
  (decreases node)
  (match node
    [(OrdEmpty) 0]
    [(OrdBranch _ _ _ l r)
     (+ 1 (max (ordmap--true-height l) (ordmap--true-height r)))]))

(defspec ordmap--size [k v] [node] -> int
  (decreases node)
  (match node
    [(OrdEmpty) 0]
    [(OrdBranch _ _ _ l r)
     (+ 1 (+ (ordmap--size l) (ordmap--size r)))]))

(defspec ordmap--all-keys [k: Ord v] [node pred] -> bool
  (decreases node)
  (match node
    [(OrdEmpty) true]
    [(OrdBranch _ key _ l r)
     (and (pred key)
          (ordmap--all-keys l pred)
          (ordmap--all-keys r pred))]))

(defspec ordmap--avl-wf? [k: Ord v] [node] -> bool
  (decreases node)
  (match node
    [(OrdEmpty) true]
    [(OrdBranch h key _ l r)
     (let [hl (ordmap--true-height l)
           hr (ordmap--true-height r)
           bf (- hl hr)]
       (and (valid-ord? key)
            (= h (+ 1 (max hl hr)))
            (<= -1 bf) (<= bf 1)
            (ordmap--all-keys l (fn [x] (< x key)))
            (ordmap--all-keys r (fn [x] (> x key)))
            (ordmap--avl-wf? l)
            (ordmap--avl-wf? r)))]))

(invariant OrdMap [k: Ord v] [^OrdMap m]
  (match m
    [(OrdMap len root)
     (and (<= 0 len)
          (< len 9223372036854775807)
          (ordmap--avl-wf? root)
          (= len (ordmap--size root)))]))
```

**Height overflow safety (`lemma-avl-fib-bound`):** By induction on `node`, any AVL tree with `(ordmap--avl-wf? node)` and height `h` contains at least `fib(h + 2) - 1` nodes. Since `len < i64::MAX`, `h <= 91`, proving statically that `(+ 1 (max hl hr))` and `(- hl hr)` in `ordmap--node` and `ordmap--balance` never overflow `i64`.

---

## 3. Mathematical Model (`defmodel`) and In-Order Sequence

We define both the functional `(Map k v)` model and the in-order `(Seq (tuple k v))` traversal model:

```clojure
(defspec ordmap--node-model [k: Ord v] [node] -> (Map k v)
  (decreases node)
  (match node
    [(OrdEmpty) (map-empty)]
    [(OrdBranch _ key val l r)
     (map-insert (map-union (ordmap--node-model l) (ordmap--node-model r))
                 key val)]))

(defmodel (OrdMap k v) -> (Map k v) ordmap-model [m]
  (match m
    [(OrdMap _ root) (ordmap--node-model root)]))

(defspec ordmap--inorder-seq [k: Ord v] [node] -> (Seq (tuple k v))
  (decreases node)
  (match node
    [(OrdEmpty) (seq-empty)]
    [(OrdBranch _ key val l r)
     (seq-concat (seq-push (ordmap--inorder-seq l) (tuple key val))
                 (ordmap--inorder-seq r))]))
```

Two foundational bridge lemmas connect the two views:
- **`lemma-avl-disjoint-subtrees`:** Under `(ordmap--avl-wf? (OrdBranch h k v l r))`, `(map-keys (ordmap--node-model l))`, `{k}`, and `(map-keys (ordmap--node-model r))` are pairwise disjoint, so `(ordmap--size node) == (map-len (ordmap--node-model node))`.
- **`lemma-inorder-strictly-sorted`:** Under `(ordmap--avl-wf? node)`:
  1. `(seq-strictly-sorted? (seq-map fst (ordmap--inorder-seq node)))` (using `lemma-strictly-sorted-concat` from `std/spec.wilo`).
  2. For every `key`, `(map-get (ordmap--node-model node) key) == (Some val)` iff `(tuple key val)` appears (uniquely) in `(ordmap--inorder-seq node)`.

---

## 4. Verifying Rotations, Deletion, and `(unreachable)` Impossibility

### 4.1 Single and Double Rotations (`ordmap--balance`)

`ordmap--balance [k v l r]` is called whenever one child's height changed by at most `1` during `ordmap--insert`, `ordmap--pop-min`, or `ordmap--remove`:

```clojure
(defn ^pure ^total ordmap--balance [k v l r]
  (requires (and (valid-ord? k)
                 (ordmap--avl-wf? l)
                 (ordmap--avl-wf? r)
                 (ordmap--all-keys l (fn [x] (< x k)))
                 (ordmap--all-keys r (fn [x] (> x k)))
                 (<= -2 (- (ordmap--height l) (ordmap--height r)))
                 (<= (- (ordmap--height l) (ordmap--height r)) 2)))
  (ensures [res]
    (let [hmax (max (ordmap--height l) (ordmap--height r))]
      (and (ordmap--avl-wf? res)
           (= (ordmap--node-model res)
              (map-insert (map-union (ordmap--node-model l)
                                     (ordmap--node-model r)) k v))
           (= (ordmap--size res) (+ 1 (+ (ordmap--size l) (ordmap--size r))))
           (<= hmax (ordmap--height res))
           (<= (ordmap--height res) (+ hmax 1)))))
  ...)
```

Case analysis over `bf = h(l) - h(r)` verifies all four rotations automatically via linear arithmetic over child heights:
- **LL (`bf == 2`, `h(ll) >= h(lr)`):** `ordmap--rot-right` yields root `lk` with children `ll` and `(k, lr, r)`; balance factors lie in `{-1, 0, 1}` and BST order `ll < lk < lr < k < r` is preserved.
- **LR (`bf == 2`, `h(ll) < h(lr)`):** `lr` must have height `h(r) + 1 >= 1` (non-empty `OrdBranch`), so `(ordmap--rot-left lk lv ll lr)` succeeds and outer `ordmap--rot-right` restores `bf ∈ {-1, 0, 1}` with height `h(r) + 2`.
- **RR (`bf == -2`, `h(rr) >= h(rl)`):** Symmetric to LL via `ordmap--rot-left`.
- **RL (`bf == -2`, `h(rr) < h(rl)`):** Symmetric to LR via `ordmap--rot-right` then `ordmap--rot-left`.

### 4.2 Minimum-Successor Extraction (`ordmap--pop-min`) & `ordmap--remove`

```clojure
(defn ^pure ^total ordmap--pop-min [node]
  (requires (and (ordmap--avl-wf? node) (!= node (OrdEmpty))))
  (decreases node)
  (ensures [res]
    (match res
      [(tuple mk mv new-node)
       (and (ordmap--avl-wf? new-node)
            (= (map-get (ordmap--node-model node) mk) (Some mv))
            (ordmap--all-keys new-node (fn [x] (> x mk)))
            (= (ordmap--node-model new-node) (map-remove (ordmap--node-model node) mk))
            (= (ordmap--size new-node) (- (ordmap--size node) 1))
            (or (= (ordmap--height new-node) (ordmap--height node))
                (= (ordmap--height new-node) (- (ordmap--height node) 1))))]))
  ...)
```

In `ordmap--remove`, when `(= key k)` and both `l` and `r` are non-empty, `ordmap--pop-min r` returns `(tuple mk mv new-r)` with every key in `l < k < mk <` every key in `new-r` and `|h(l) - h(new-r)| <= 2`. Therefore `(ordmap--balance mk mv l new-r)` satisfies its precondition, restores `ordmap--avl-wf?`, and drops only `key` from `ordmap--node-model`.

### 4.3 Proving All 5 `(unreachable)` Sites Dead

| Function (`std/ordmap.wilo`) | Line | Branch | Unreachability Proof |
| :--- | :---: | :--- | :--- |
| `ordmap--rot-right` | 27 | `l` is `OrdEmpty` | Precondition `(>= (ordmap--height l) 1)` contradicts `height(OrdEmpty) == 0`. |
| `ordmap--rot-left` | 33 | `r` is `OrdEmpty` | Precondition `(>= (ordmap--height r) 1)` contradicts `height(OrdEmpty) == 0`. |
| `ordmap--balance` | 43 | `bf > 1`, `l` is `OrdEmpty` | `h(r) >= 0` and `h(l) - h(r) > 1` imply `h(l) >= 2`, contradicting `OrdEmpty`. |
| `ordmap--balance` | 50 | `bf < -1`, `r` is `OrdEmpty` | `h(l) >= 0` and `h(l) - h(r) < -1` imply `h(r) >= 2`, contradicting `OrdEmpty`. |
| `ordmap--pop-min` | 80 | `node` is `OrdEmpty` | Precondition `(!= node (OrdEmpty))` satisfied by `ordmap--remove` (line 111) and recursive `l != OrdEmpty` arm (line 85). |

---

## 5. Public API Contracts & Ordered Traversals

| Function | Verified Postcondition |
| :--- | :--- |
| `ordmap-empty []` | `(= (ordmap-model res) (map-empty))` |
| `ordmap-len [m]` | `(= res (map-len (ordmap-model m)))` |
| `ordmap-empty? [m]` | `(<=> res (= (map-len (ordmap-model m)) 0))` |
| `ordmap-get [m key]` | `(= res (map-get (ordmap-model m) key))` (requires `valid-ord? key`) |
| `ordmap-contains? [m key]` | `(<=> res (map-contains? (ordmap-model m) key))` |
| `ordmap-set [m key val]` | `(= (ordmap-model res) (map-insert (ordmap-model m) key val))` |
| `ordmap-remove [m key]` | `(= (ordmap-model res) (map-remove (ordmap-model m) key))` |
| `ordmap-min [m]` | `(None)` iff empty; `(Some (tuple k v))` with `k` strictly minimal in `(ordmap-model m)` |
| `ordmap-max [m]` | `(None)` iff empty; `(Some (tuple k v))` with `k` strictly maximal in `(ordmap-model m)` |
| `ordmap-fold [f init m]` | `(= res (seq-foldl (fn [acc kv] (f acc (fst kv) (snd kv))) init (ordmap--inorder-seq m.root)))` (strictly ascending key order!) |
| `ordmap-fold-range [f init m lo hi]` | Equals `seq-foldl` over `(seq-filter (in-range? lo hi) (ordmap--inorder-seq m.root))`; pruning left when `k <= lo` and right when `k >= hi` is proved both sound and complete by BST order! |
| `ordmap-map-values [f m]` | Preserves keys/structure/balance (`h` unchanged) and maps every value `v` to `(f k v)` |
| `ordmap-from-array [arr]` | Last-wins fold of `map-insert` over `(array-seq arr)` |
| `ordmap-to-array [m]` | `(= (array-seq res) (ordmap--inorder-seq m.root))`, hence `(seq-strictly-sorted? (seq-map fst (array-seq res)))`! |

All recursive helpers terminate cleanly with `(decreases node)` (structural recursion on `OrdNode`), except `ordmap--from-array-loop` which uses `(decreases (- n i))`.

---

## 6. End-to-End Example

```clojure
;; Verify with: wilo verify std/spec.wilo std/option.wilo std/ordmap.wilo app.wilo

(defn ^pure ^total sorted-unique-keys [pairs]
  (ensures [arr]
    (and (seq-strictly-sorted? (seq-map fst (array-seq arr)))
         (forall [k]
           (<=> (exists [^int i]
                  (and (<= 0 i) (< i (array-len arr))
                       (= (fst (array-get arr i)) k)))
                (exists [^int j]
                  (and (<= 0 j) (< j (array-len pairs))
                       (= (fst (array-get pairs j)) k)))))))
  (ordmap-to-array (ordmap-from-array pairs)))
```

---

## 7. Verification Strategy

1. **Full `std/ordmap.wilo` verification (`wilo verify`):**
   - Discharge all internal helper contracts (`ordmap--rot-right`, `ordmap--rot-left`, `ordmap--balance`, `ordmap--get`, `ordmap--insert`, `ordmap--pop-min`, `ordmap--remove`, `ordmap--min`, `ordmap--max`, `ordmap--fold`, `ordmap--fold-range`, `ordmap--map-values`, `ordmap--to-array`) and all 14 public API contracts with zero `assume`s.
   - Verify all 5 `(unreachable)` sites are statically unreachable.
2. **Negative mutation tests (`tests/verify_ordmap.rs`):**
   - Removing the double-rotation check (`(< (ordmap--height ll) (ordmap--height lr))`), inverting the range-pruning comparison (`(> k bound)` to `(>= k bound)`), or passing an unguarded `f64` key without `(not (nan? k))` must fail `wilo verify`.
3. **Zero-overhead erasure & runtime regression:**
   - Assert byte-identical `.wat` output for `examples/ordmap.wilo` and full pass of `tests/collections.rs` under `wasmtime`.
