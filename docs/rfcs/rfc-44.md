# RFC-44: Formally Verified Persistent Vector (`std/vec.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-6 (`docs/rfcs/rfc-6.md`), RFC-21 (`docs/rfcs/rfc-21.md`), RFC-23 (`docs/rfcs/rfc-23.md`), RFC-29 (`docs/rfcs/rfc-29.md`), RFC-32 (`docs/rfcs/rfc-32.md`), RFC-37 (`docs/rfcs/rfc-37.md`), RFC-43 (`docs/rfcs/rfc-43.md`)
- **Target:** Complete formal verification of Wilo's persistent 32-way bit-partitioned trie vector (`std/vec.wilo`), proving trap-freedom, `unreachable` impossibility, termination, persistence, and exact `(Seq a)` refinement

---

## 1. Summary

Wilo's `std/vec.wilo` (RFC-6) implements a Clojure-style persistent 32-way bit-partitioned vector with a 32-element tail buffer (`Vec` and `VecNode`). Its efficiency depends on tight bitwise arithmetic (`vec--tail-offset`, `(bit-and (shr-u i level) 31)`, `(> (shr-u len 5) (shl 1 shift))`), dense left-packed 32-way trie structure, and **seven `(unreachable)` branches** asserting that internal trie levels match `VecBranch` vs. `VecLeaf`. A single off-by-one bug in root growth, tail popping, or height collapse would manifest as a Wasm trap (`array.get` out of bounds or `unreachable`).

RFC-44 specifies the full formal verification of `std/vec.wilo`:
1. Formalizing the exact representation invariants of `Vec` (`len`, `shift`, `root`, `tail`) and `VecNode` (`VecBranch`, `VecLeaf`).
2. Mapping `(Vec a)` to the mathematical sequence `(Seq a)` via `defmodel`.
3. Proving **every single `(unreachable)` branch** in `std/vec.wilo` is mathematically unreachable under the `Vec` invariant.
4. Proving **trap-freedom** (all `array-get`, `array-set`, `array-slice`, `array-push`, and `array-init` calls are in bounds and non-overflowing), **termination**, **persistence**, and **exact `(Seq a)` functional equivalence** for every public API function (`vec-empty`, `vec-len`, `vec-empty?`, `vec-get`, `vec-set`, `vec-push`, `vec-pop`, `vec-peek`, `vec-fold`, `vec-map`, `vec-from-array`, `vec-to-array`).

All contracts, invariants, ghost models, and proof lemmas erase completely during normal `wilo build` / `wilo run` with zero runtime overhead.

### Goals (Milestone 44)
- Formalize complete `Vec` and `VecNode` invariants (radix `shift`, `vec--tail-offset`, dense 32-way prefix completeness, and exact element counts) without altering `std/vec.wilo`'s runtime data layout.
- Prove every one of the 7 `(unreachable)` sites and every array indexing/slicing/pushing call in `std/vec.wilo` is mathematically trap-free.
- Establish exact `(Seq a)` refinement via `defmodel` for all 12 public `vec-*` functions and persistence across updates.

### Non-Goals
- Changing `std/vec.wilo` to an RRB-tree (relaxed radix balanced tree) or adding `O(log n)` concat/split operations.
- Runtime uniqueness/transient optimization of `Vec` (handled separately by RFC-10 / RFC-39).
- Proving cache-locality or constant-factor wall-clock speedups.

---

## 2. Exact Representation Invariants

Recall the real types in `std/vec.wilo`:

```clojure
(deftype VecNode [a]
  (VecBranch (array (VecNode a)))
  (VecLeaf (array a)))

(defrecord Vec [a]
  [^i64 len
   ^i64 shift
   ^(VecNode a) root
   ^(array a) tail])
```

### 2.1 Node-Level Structural Invariants (`defspec`)

A `VecNode` at radix `level` (`level >= 0`, `level % 5 == 0`) holds a sequence of elements whose exact count is `vec--node-count(level, node)`. Each internal subtree at `level` has capacity `pow2(level + 5)` (i.e., `32` elements at `level == 0`, `1024` at `level == 5`, `32768` at `level == 10`, ...).

```clojure
;; A full subtree at `level` contains exactly 2^(level + 5) elements.
(defspec vec--full-node? [a] [^int level node] -> bool
  (requires (and (>= level 0) (= (mod level 5) 0)))
  (decreases level)
  (if (= level 0)
    (match node
      [(VecLeaf arr)   (= (array-len arr) 32)]
      [(VecBranch _)   false])
    (match node
      [(VecBranch cs)
       (and (= (array-len cs) 32)
            (forall [^int k]
              (==> (and (<= 0 k) (< k 32))
                   (vec--full-node? (- level 5) (array-get cs k)))))]
      [(VecLeaf _)     false])))

;; A left-packed non-empty trie node at `level` (>= 5):
;; - 1 <= (array-len cs) <= 32
;; - All children 0..(n-2) are full subtrees of capacity 2^level
;; - The rightmost child (n-1) is either a full leaf (level == 5)
;;   or a left-packed non-empty trie node at (level - 5)
(defspec vec--trie-wf? [a] [^int level node] -> bool
  (requires (and (>= level 0) (= (mod level 5) 0)))
  (decreases level)
  (if (= level 0)
    (vec--full-node? 0 node)
    (match node
      [(VecBranch cs)
       (let [n (array-len cs)]
         (and (<= 1 n) (<= n 32)
              (forall [^int k]
                (==> (and (<= 0 k) (< k (- n 1)))
                     (vec--full-node? (- level 5) (array-get cs k))))
              (vec--trie-wf? (- level 5) (array-get cs (- n 1)))))]
      [(VecLeaf _) false])))
```

### 2.2 Record Invariant (`invariant` on `Vec`)

Let `MAX_VEC_LEN = (shl 1 60)` (bounding `shift <= 55` so `(shl 1 shift)` never wraps Wasm's 6-bit `i64.shl` shift mask and `(+ len 1)` never overflows signed `i64`):

```clojure
(defspec vec--node-size [a] [node] -> int
  (decreases node)
  (match node
    [(VecLeaf arr)  (array-len arr)]
    [(VecBranch cs) (vec--children-size cs 0 (array-len cs))]))

(invariant Vec [a] [^Vec v]
  (match v
    [(Vec len shift root tail)
     (let [toff (vec--tail-offset len)]
       (and (<= 0 len) (< len (shl 1 60))
            (>= shift 5) (<= shift 55) (= (mod shift 5) 0)
            (= (array-len tail) (- len toff))
            (if (= len 0)
              (and (= shift 5) (= toff 0) (= root (VecBranch (array))))
              (and (<= 1 (array-len tail)) (<= (array-len tail) 32)
                   (if (= toff 0)
                     (and (= shift 5) (= root (VecBranch (array))))
                     (and (vec--trie-wf? shift root)
                          (= (vec--node-size root) toff)
                          (<= toff (pow2 (+ shift 5)))
                          ;; Canonical minimal height: shift > 5 implies >= 2 root children
                          (==> (> shift 5)
                               (match root
                                 [(VecBranch cs) (>= (array-len cs) 2)]
                                 [(VecLeaf _)    false]))))))))]))
```

Notice how tightly this captures the real `std/vec.wilo` behavior:
- When `0 <= len <= 32`, `toff == 0`, `shift == 5`, `root == (VecBranch (array))`, and `tail` holds all `len` elements.
- When `len > 32`, `toff = (bit-and (- len 1) (bit-not 31))` is a positive multiple of `32`, `root` is a well-formed left-packed trie holding exactly `toff` elements, and `tail` holds the remaining `1..=32` elements.
- When `shift > 5`, `root` has at least `2` children (so `toff > pow2(shift)`), guaranteeing that `vec-pop`'s single-child height collapse (`(= (array-len children) 1)`) always restores minimal height.

---

## 3. Mathematical Model (`defmodel`)

We connect `(Vec a)` to `(Seq a)` by flattening `root` left-to-right and concatenating `tail`:

```clojure
(defspec vec--node-model [a] [node] -> (Seq a)
  (decreases node)
  (match node
    [(VecLeaf arr)  (array-seq arr)]
    [(VecBranch cs) (vec--children-model cs 0 (array-len cs))]))

(defmodel (Vec a) -> (Seq a) vec-model [v]
  (match v
    [(Vec _ _ root tail)
     (seq-concat (vec--node-model root) (array-seq tail))]))
```

Key structural bridge lemma (proved once by induction on `level` using `lemma-radix32-decompose` and `lemma-seq-concat-index` from `std/spec.wilo`):

- **`lemma-trie-index-equiv`:** If `(vec--trie-wf? level node)` and `0 <= i < (vec--node-size node)`, then:
  1. For `level == 0`, `node` is `(VecLeaf arr)` with `(array-get arr (bit-and i 31)) == (seq-get (vec--node-model node) i)`.
  2. For `level > 0`, `node` is `(VecBranch cs)`, `subidx = (bit-and (shr-u i level) 31)` satisfies `0 <= subidx < (array-len cs)`, and `i`'s remainder `(bit-and i (- (pow2 level) 1))` is in bounds for `(array-get cs subidx)` and resolves to `(seq-get (vec--node-model node) i)`.

---

## 4. Proving Every `(unreachable)` Unreachable & Trap-Freedom

Every `(unreachable)` site in `std/vec.wilo` is statically discharged by `wilo verify` (proving the branch path condition is unsatisfiable):

| Function (`std/vec.wilo`) | Line | Branch | Unreachability Proof Obligation |
| :--- | :---: | :--- | :--- |
| `vec--walk-leaf` | 26 | `level == 0`, `(VecBranch _)` | Precondition `(vec--trie-wf? level node)` at `level == 0` forces `VecLeaf`. |
| `vec--walk-leaf` | 32 | `level != 0`, `(VecLeaf _)` | Precondition `level > 0` and `(vec--trie-wf? level node)` forces `VecBranch`. |
| `vec--do-set` | 45 | `level == 0`, `(VecBranch _)` | Same level-matching invariant on `vec--trie-wf?`. |
| `vec--do-set` | 51 | `level != 0`, `(VecLeaf _)` | Same level-matching invariant on `vec--trie-wf?`. |
| `vec--push-tail` | 68 | `(VecLeaf _)` | Precondition `level >= 5` and `(vec--trie-wf? level parent)` (or empty root `VecBranch (array)` at `level == 5`) forces `VecBranch`. |
| `vec--pop-tail` | 85 | `(VecLeaf _)` | Precondition `level >= 5`, `toff > 0`, and `(vec--trie-wf? level node)` forces `VecBranch`. |
| `vec-pop` | 182 | `shift > 5`, `popped` is `(VecLeaf _)` | Postcondition of `vec--pop-tail` at `level = shift > 5`: whenever it returns `(Some popped)`, `popped` is a `VecBranch` with `1 <= (array-len children) <= 32`. |

### Key Arithmetic & Bounds Proofs

- **Root overflow check in `vec-push` (line 156):**
  When `(- len (vec--tail-offset len)) == 32`, `len = toff + 32` is a positive multiple of `32`. By `lemma-radix32-decompose`, `(> (shr-u len 5) (shl 1 shift))` holds iff `toff == pow2(shift + 5)` (i.e., `root` is a `vec--full-node?` at `shift`).
  - **Overflow branch:** `new-root = (VecBranch (array root (vec--new-path shift (VecLeaf tail))))` satisfies `(vec--trie-wf? (+ shift 5) new-root)` with exactly 2 children (preserving minimal height) and `shift + 5 <= 55` (given precondition `len + 1 < MAX_VEC_LEN`).
  - **In-place trie branch:** `toff < pow2(shift + 5)`, so `subidx = (bit-and (shr-u (- len 1) level) 31)` satisfies `subidx <= (array-len children)` and `< 32` at every recursive call of `vec--push-tail`, guaranteeing `array-get`, `array-set`, and `array-push` are strictly in bounds and never exceed width 32.
- **Tail lookup on `vec-pop` (line 171):**
  When `len > 1` and `(- len toff) == 1`, `len >= 33` and `toff = len - 1 >= 32`. Thus `(- len 2) = toff - 1` lies in `[0, toff)`, so `(vec--array-for v (- len 2))` walks `root` to the rightmost full `VecLeaf` of length `32`, and `(vec--pop-tail shift root len)` indexes `subidx = (bit-and (shr-u (- len 2) level) 31) == (- (array-len children) 1) < (array-len children)`.
- **Termination:** `vec--walk-leaf`, `vec--do-set`, `vec--new-path`, `vec--push-tail`, and `vec--pop-tail` terminate with `(decreases level)` (`level` decreases by 5 each step to 0 or 5); `vec--fold-array`, `vec--fold-children`, and `vec--from-array-loop` terminate with `(decreases (- n i))`.

---

## 5. Public API Contracts (`(Seq a)` Equivalence & Persistence)

Every public function in `std/vec.wilo` is verified against `vec-model`:

| Function | Contract (in terms of `vec-model`) |
| :--- | :--- |
| `vec-empty []` | `(ensures [v] (= (vec-model v) (seq-empty)))` |
| `vec-len [v]` | `(ensures [n] (= n (seq-len (vec-model v))))` |
| `vec-empty? [v]` | `(ensures [b] (<=> b (= (seq-len (vec-model v)) 0)))` |
| `vec-get [v ^i64 i]` | `(ensures [r] (if (and (<= 0 i) (< i (seq-len (vec-model v)))) (= r (Some (seq-get (vec-model v) i))) (= r (None))))` |
| `vec-set [v ^i64 i val]` | `(ensures [r] (if (and (<= 0 i) (< i (seq-len (vec-model v)))) (exists [v2] (and (= r (Some v2)) (= (vec-model v2) (seq-update (vec-model v) i val)))) (= r (None))))` |
| `vec-push [v val]` | `(requires (< (vec-len v) (- (shl 1 60) 1)))` `(ensures [v2] (= (vec-model v2) (seq-push (vec-model v) val)))` |
| `vec-pop [v]` | `(ensures [r] (if (= (seq-len (vec-model v)) 0) (= r (None)) (exists [v2] (and (= r (Some v2)) (= (vec-model v2) (seq-slice (vec-model v) 0 (- (seq-len (vec-model v)) 1)))))))` |
| `vec-peek [v]` | `(ensures [r] (if (= (seq-len (vec-model v)) 0) (= r (None)) (= r (Some (seq-get (vec-model v) (- (seq-len (vec-model v)) 1))))))` |
| `vec-from-array [arr]` | `(ensures [v] (= (vec-model v) (array-seq arr)))` |
| `vec-to-array [v]` | `(ensures [arr] (= (array-seq arr) (vec-model v)))` |
| `vec-fold [f init v]` | `(ensures [acc] (= acc (seq-foldl f init (vec-model v))))` (for `^pure` `f`) |
| `vec-map [f v]` | `(ensures [v2] (and (= (seq-len (vec-model v2)) (seq-len (vec-model v))) (forall [^int i] (==> (and (<= 0 i) (< i (seq-len (vec-model v)))) (= (seq-get (vec-model v2) i) (f (seq-get (vec-model v) i)))))))` |

**Persistence** follows immediately from Wilo's pure value semantics plus the relational contracts above: calling `vec-set`, `vec-push`, or `vec-pop` on `v` produces a new `v2` whose `vec-model` reflects the update while `v`'s model is untouched.

---

## 6. End-to-End Example

```clojure
;; Verify with: wilo verify std/spec.wilo std/option.wilo std/vec.wilo app.wilo

(defn ^pure ^total push-pop-roundtrip [v x]
  (requires (< (vec-len v) (- (shl 1 60) 1)))
  (ensures [res]
    (and (= (vec-len res) (vec-len v))
         (= (vec-model res) (vec-model v))))
  (let [v1 (vec-push v x)]
    ;; SMT proves (vec-pop v1) is guaranteed (Some v2) since (vec-len v1) > 0
    (match (vec-pop v1)
      [(Some v2)
       (assert-by (= (vec-model v2) (vec-model v))
         (lemma-seq-push-pop (vec-model v) x))
       v2]
      [(None) (unreachable)])))
```

Here, even the caller's `(None) -> (unreachable)` is statically proved unreachable using only `vec-push` and `vec-pop`'s public `(Seq a)` contracts—without exposing `VecNode` internals.

---

## 7. Verification Strategy

1. **Full `std/vec.wilo` verification (`wilo verify`):**
   - Discharge all internal helper contracts (`vec--tail-offset`, `vec--walk-leaf`, `vec--array-for`, `vec--do-set`, `vec--new-path`, `vec--push-tail`, `vec--pop-tail`, `vec--fold-*`, `vec--map-node`, `vec--from-array-loop`) and all 12 public API functions with zero `assume`s.
   - Confirm all 7 `(unreachable)` sites verify as dead code.
2. **Negative mutation tests (`tests/verify_vec.rs`):**
   - Perturbing `vec--tail-offset` (e.g., `(< len 33)`), changing `vec-push`'s overflow guard from `>` to `>=`, or omitting `vec-pop`'s height collapse when `(= (array-len children) 1)` must be caught by `wilo verify`.
3. **Zero-overhead erasure & runtime regression:**
   - Verify `wilo build std/option.wilo std/vec.wilo examples/vec.wilo` produces byte-identical `.wat` to the unannotated `std/vec.wilo` and passes all existing `tests/collections.rs` tests under `wasmtime`.
