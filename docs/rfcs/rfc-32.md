# RFC-32: Structural and Well-Founded Induction Automation (`by-induction`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-22 (`docs/rfcs/rfc-22.md`), RFC-29 (`docs/rfcs/rfc-29.md`), RFC-31 (`docs/rfcs/rfc-31.md`)
- **Target:** Automated structural induction over recursive ADTs and well-founded/strong induction over `int` measures via `(by-induction ...)` lowering to terminating recursive `deflemma`s

---

## 1. Summary

In RFC-31, every inductive proof over an algebraic data type (`List`, `Tree`, `OrdMap`, `HashNode`) or non-negative integer (`int >= 0`) is written manually as a recursive `deflemma` with a `match`/`if` case split and explicit recursive calls for every inductive hypothesis. While this Curry-Howard style is completely transparent and sound, 80% of inductive lemmas over standard-library data structures follow identical boilerplate: match on `x`, invoke the lemma recursively on every recursive child field (preserving other arguments), and let SMT close each case.

RFC-32 introduces **`(by-induction ...)`**—a hygienic, sound proof-lowering construct in `src/verify/proof.rs` that automates both **structural induction** over recursive `deftype`s and **strong/well-founded induction** over `int` measures, while still allowing custom per-case proof hints whenever SMT needs extra help:

1. **Structural ADT induction:** `(by-induction x)` inside a `deflemma` (or `assert-by`) inspects the `deftype` definition of `x` (RFC-22), generates an exhaustive `match x` over every constructor, automatically emits inductive-hypothesis calls on every recursive subterm (including nested tuples/arrays of subterms where applicable), and lets the solver discharge each constructor arm.
2. **Natural-number & strong `int` induction:** `(by-induction ^int n)` generates the base case (`n = 0`) and step case (`n > 0` with IH for `n - 1`), while `(by-induction :strong m)` binds an explicit strong inductive hypothesis valid for **all** `k` with `0 <= k < m`.
3. **Custom case overrides:** Users can supply explicit proof hints for specific constructors or the inductive step while letting all trivial cases close automatically.
4. **Purely syntactic/VerifyIR lowering (no new trusted base):** Every `(by-induction ...)` lowers to ordinary RFC-31 `deflemma` + `match`/`if` + recursive calls, checked by the exact same RFC-29 termination checker and RFC-19 VC generator.

### Goals
- Eliminate repetitive structural induction boilerplate across `std/ordmap.wilo`, `std/hashmap.wilo`, `std/vec.wilo`, and user ADTs.
- Keep the trusted computing base (TCB) unchanged: `by-induction` never introduces new axioms—it strictly lowers to terminating recursive proof code checked by RFC-29 and RFC-31.
- Support both top-level `deflemma` bodies and inline `(assert-by (forall ...) (by-induction ...))` proofs.
- Produce clear, constructor-specific failure diagnostics (e.g., `"inductive step failed for constructor Node(_, left, right)"`).

### Non-Goals
- Automatic generalization of induction hypotheses (e.g., ACL2-style accumulator generalization—users explicitly generalize the lemma statement when needed).
- Mutually inductive simultaneous synthesis across multiple lemmas without explicit `deflemma` signatures (mutual `deflemma`s may still use `(by-induction ...)` individually, calling each other in custom arms).
- Coinduction or transfinite ordinal induction beyond RFC-29 lexicographic `int`/ADT measures.

---

## 2. Language Surface

### 2.1 Structural Induction on ADTs

Inside a `deflemma`, `(by-induction x)` performs structural induction on parameter `x` (whose type is a `deftype` `D`):

```clojure
;; Trivial structural induction — zero boilerplate
(deflemma append-assoc [^(List a) xs ^(List a) ys ^(List a) zs]
  (ensures (= (append (append xs ys) zs) (append xs (append ys zs))))
  (by-induction xs))
```

When one or more constructors require extra hints (e.g., calling a helper lemma or a `calc` chain), optional case arms override only those constructors while all other constructors are auto-discharged:

```clojure
(deflemma rev-append [^(List a) xs ^(List a) ys]
  (ensures (= (rev (append xs ys)) (append (rev ys) (rev xs))))
  (by-induction xs
    [(Nil)      (append-nil-right (rev ys))]
    [(Cons h t) (append-assoc (rev ys) (rev t) (Cons h (Nil)))]))
```

- In the `(Cons h t)` override arm above, the inductive hypothesis `(rev-append t ys)` is **already emitted automatically** before the user's hint expression runs!
- For a multi-recursive constructor like `(Node k v h left right)` in `std/ordmap.wilo`, **both** inductive hypotheses `(lemma left ...)` and `(lemma right ...)` are automatically invoked before the arm body.
- If a constructor has a non-recursive payload (e.g., `(HashBitmap bitmap children)` where `children : (array (HashNode k v))`), see Section 3.3 for array-child induction.

### 2.2 Natural-Number Induction (`int` / `i64`)

When `n` has type `int`, `i64`, or `i32` (with `(>= n 0)` provable from `requires`):

```clojure
(deflemma sum-gauss [^int n]
  (requires (>= n 0))
  (ensures (= (* 2 (sum-to n)) (* n (+ n 1))))
  (by-induction n))
```

Custom arms use `0` (base) and `(- n 1)` / `:step`:

```clojure
(deflemma pow2-ge-succ [^int n]
  (requires (>= n 0))
  (ensures (>= (pow2 n) (+ n 1)))
  (by-induction n
    [:base nil]
    [:step (assert-proof (>= (pow2 (- n 1)) n))]))
```

### 2.3 Strong (Complete) Induction on Measures (`:strong`)

For divide-and-conquer algorithms (mergesort, binary search, Euclidean GCD, AVL rotations where subproblems shrink by more than 1, e.g. `n / 2`), simple `n - 1` induction is insufficient. `(by-induction :strong measure-expr)` provides strong induction over any non-negative `int` measure `m`:

```clojure
(deflemma div2-terminates-log [^int n]
  (requires (>= n 1))
  (ensures (>= (log2-floor n) 0))
  (by-induction :strong n
    (if (= n 1)
      nil
      (ih (/ n 2)))))
```

- Inside `:strong`, `ih` is a locally bound proof helper accepting arguments `(a1' ... ak')` whose measure `m'` satisfies `0 <= m' < m` and whose preconditions hold, lowering directly to a recursive call to the enclosing `deflemma` (verified by RFC-29 `(decreases measure-expr)`).
- Multiple variables may vary between the caller and the IH call (e.g., `(ih lo mid)` or `(ih (cdr xs) (+ acc 1))`).

### 2.4 Inline Induction Inside `assert-by`

`(by-induction ...)` can also prove an inline universally quantified formula inside `(assert-by ...)` without naming a top-level `deflemma`:

```clojure
(assert-by (forall [^(List i64) xs] (= (append xs (Nil)) xs))
  (by-induction xs))
```

`src/verify/proof.rs` synthesizes a private, hygienically named local `deflemma` capturing the in-scope immutable variables (and `Γ` facts needed), checks it, and invokes it to establish the `forall`.

---

## 3. Hygienic Lowering Rules (`src/verify/proof.rs`)

### 3.1 Structural ADT Lowering

Given `(deflemma L [p1 ... pi ... pn] (requires P) (ensures Q) (by-induction pi overrides...))` where `pi : D`:

1. **Synthesize `(decreases pi)`** (if not explicitly provided by the user).
2. **Generate `match pi`** with one arm per constructor `C(f1, ..., fk)` of `D`:
   - If the user provided an override arm `[(C x1 ... xk) hint]`, reuse the user's pattern variable names `x1 ... xk`.
   - Otherwise generate fresh hygienic names `__ind_f1 ... __ind_fk`.
3. **Collect recursive subterms:** For each constructor field `xj` whose type is `D` (or instantiates `D` with identical type parameters):
   - Emit recursive call `(L p1 ... xj ... pn)` **guarded by** `P[pi := xj]` if `P` mentions `pi`:
     - If `P` is provably hereditary (holds for `xj`), emit `(L p1 ... xj ... pn)` directly.
     - If `P[pi := xj]` is not trivially implied, emit `(if P[pi := xj] (L p1 ... xj ... pn) nil)` so well-typedness and precondition checks never fail spuriously on non-hereditary preconditions, while still giving the IH whenever `P[pi := xj]` holds.
4. **Append user hint** (if an override arm was supplied) or `nil`.

*Example desugaring of `append-assoc`:*
```clojure
(deflemma append-assoc [^(List a) xs ^(List a) ys ^(List a) zs]
  (ensures (= (append (append xs ys) zs) (append xs (append ys zs))))
  (decreases xs)
  (match xs
    [(Nil) nil]
    [(Cons __ind_0 __ind_1)
     (do
       (append-assoc __ind_1 ys zs)
       nil)]))
```

### 3.2 `int` & `:strong` Lowering

- **Simple `int` induction `(by-induction n ...)`:**
  Lowers to `(decreases n)` plus:
  ```clojure
  (if (= n 0)
    base-hint
    (do
      (L p1 ... (- n 1) ... pn)
      step-hint))
  ```
  (Checks `(>= n 0)` via the lemma's `requires` or emits `E-IND-002`.)
- **Strong induction `(by-induction :strong m body)`:**
  Lowers to `(decreases m)` with `ih` bound to recursive invocations of `L`. Every `(ih args...)` call emits the standard RFC-29 termination VC `(and (<= 0 m[args']) (< m[args'] m))` and precondition VC `P[args']`.

### 3.3 Nested Recursive Arrays (e.g., `HashNode` / `VecNode`)

Data structures like `std/hashmap.wilo`'s `(HashBitmap i32 (array (HashNode k v)))` store recursive children inside an `(array D)` field rather than direct constructor fields. For any field `arr : (array D)`:
- RFC-22 defines `dt_size_HashNode` to satisfy `(forall [^i64 i] (==> (and (<= 0 i) (< i (array-len arr))) (< (dt_size (array-get arr i)) (dt_size node))))`.
- `(by-induction node)` emits a quantified inductive hypothesis assumption for the array field:
  ```clojure
  (assert-proof
    (forall [^i64 __i]
      (==> (and (<= 0 __i) (< __i (array-len children)))
           (let [child (array-get children __i)]
             (==> P[node := child] Q[node := child])))))
  ```
  justified internally by a sound quantified-call lowering rule verified via RFC-29 (`dt_size(child) < dt_size(node)`). This makes proving properties of 32-way HAMTs and `Vec` radix trees concise and natural.

---

## 4. Compiler Module Impacts

1. **`src/ast.rs` & `src/parser.rs`:** Add `Expr::ByInduction { mode: InductionMode, target: Spanned<Expr>, arms: Vec<InductionArm> }`.
2. **`src/typecheck/infer.rs`:** Validate `by-induction` appears only in proof mode (`deflemma` / `assert-by`), verify target is an inductive `deftype` or integer type, validate override arm constructor patterns against the `deftype`, and typecheck `ih` calls in `:strong` mode.
3. **`src/verify/proof.rs`:** Implement hygienic lowering from `Expr::ByInduction` to recursive `VerifyIR` proof statements before termination checking and VC generation.
4. **`src/verify/termination.rs`:** Checks the lowered `decreases` clauses identically to handwritten lemmas (preserving zero TCB expansion).
5. **`src/verify/smt/`:** Include array-element subterm axioms in `dt_size_<D>` for ADTs containing `(array D)` fields.

---

## 5. End-to-End Example

```clojure
;; Run verification: wilo verify examples/tree_induction.wilo
;; Run executable:   wilo run examples/tree_induction.wilo

(deftype Tree [a]
  (Leaf)
  (Node a (Tree a) (Tree a)))

(defspec tree-size [^(Tree a) t] -> int
  (match t
    [(Leaf) 0]
    [(Node _ l r) (+ 1 (+ (tree-size l) (tree-size r)))]))

(defspec tree-mirror [^(Tree a) t] -> (Tree a)
  (match t
    [(Leaf) (Leaf)]
    [(Node x l r) (Node x (tree-mirror r) (tree-mirror l))]))

;; Automatic structural induction over both `l` and `r` subtrees
(deflemma mirror-preserves-size [^(Tree a) t]
  (ensures (= (tree-size (tree-mirror t)) (tree-size t)))
  (by-induction t))

(deflemma mirror-involutive [^(Tree a) t]
  (ensures (= (tree-mirror (tree-mirror t)) t))
  (by-induction t))

;; Strong induction over `int`
(defspec half-steps [^int n] -> int
  (requires (>= n 0))
  (decreases n)
  (if (<= n 1)
    0
    (+ 1 (half-steps (/ n 2)))))

(deflemma half-steps-nonneg [^int n]
  (requires (>= n 0))
  (ensures (>= (half-steps n) 0))
  (by-induction :strong n
    (if (<= n 1)
      nil
      (ih (/ n 2)))))

(defn main []
  (println "RFC32_OK"))
```

---

## 6. Verification Strategy

1. **Automated induction tests (`tests/verify_induction.rs`):**
   - Structural induction on `List`, binary `Tree`, AVL `OrdMap` nodes, and `HashNode` (array-of-children subterms).
   - Natural-number induction (`sum-gauss`, `pow2-ge-succ`) and `:strong` induction (`half-steps`, binary-split lemmas).
   - Inline `(assert-by (forall ...) (by-induction ...))` proofs.
   - Override arm diagnostics: verifies failing arm reports the exact constructor name (`Node`) and user source span.
2. **Soundness negative tests:**
   - Rejects `(by-induction n)` when `(>= n 0)` is not guaranteed.
   - Rejects `(ih ...)` in `:strong` mode when the argument measure does not strictly decrease (e.g., `(ih n)` or `(ih (+ n 1))`).
   - Rejects `(by-induction x)` on non-inductive types (`str`, `f64`, function types) and outside proof mode.
3. **Runtime test:** Confirm `examples/tree_induction.wilo` erases all lemmas/inductions and prints `RFC32_OK` in `wasmtime`.
