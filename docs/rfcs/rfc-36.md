# RFC-36: Relational Verification and Refinement Equivalence Proofs (`defequiv`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-16 (`docs/rfcs/rfc-16.md`), RFC-19 (`docs/rfcs/rfc-19.md`), RFC-29 (`docs/rfcs/rfc-29.md`), RFC-31 (`docs/rfcs/rfc-31.md`)
- **Target:** Relational verification (`src/verify/relational.rs`) via `(defequiv ...)` and product-program / self-composition VC generation for algorithmic refinement equivalence and 2-safety properties

---

## 1. Summary

Standard functional contracts (RFC-14) specify *1-safety* (trace/single-run) properties: "given input `x`, output `f(x)` satisfies `Q(x, f(x))`." Many of the most valuable correctness properties in compilers, algorithms, and standard libraries are **relational (2-safety) properties** comparing **two** executions:

1. **Algorithmic refinement / equivalence:** Proving a fast, optimized implementation behaves identically to a simple, obviously-correct reference implementation—e.g., tail-recursive accumulator `sum-tr` vs. naive recursive `sum-rec`, `binary-search` vs. linear scan, `OrdMap` / `HashMap` operations vs. an abstract `Map` specification, or a compiler optimization pass vs. unoptimized semantics.
2. **2-safety properties of a single function:**
   - **Monotonicity:** `x1 <= x2 ==> f(x1) <= f(x2)`.
   - **Determinism / idempotence:** `f(f(x)) = f(x)` or `x1 ~ x2 ==> f(x1) = f(x2)`.
   - **Non-interference (information-flow security):** Two inputs agreeing on public fields (`pub1 = pub2`) produce identical public outputs regardless of differing secret inputs (`sec1 != sec2`).

While simple relational facts can be stated as ordinary RFC-31 `deflemma`s over `defspec`s, direct `deflemma` proofs break down when comparing two **executable `defn`s** (whose bodies aren't exposed as unfolded SMT axioms), two **tail-recursive `letrec` loops** that advance in lockstep, or functions with non-trivial control flow where synchronized **product-program** alignment avoids writing redundant intermediate functional specs.

RFC-36 introduces **`(defequiv ...)`** and **`src/verify/relational.rs`** implementing self-composition and lockstep product-program VC generation on `VerifyIR`.

### Goals
- Provide a dedicated, readable top-level `(defequiv name [params] (requires ...) (lhs expr1) (rhs expr2) (ensures [r1 r2] ...) proof-body...)` construct verified as a ghost relational theorem (zero runtime footprint).
- Support **both** pure spec-level equivalence (reusing RFC-31/32 proofs) and **executable `defn` / `letrec` equivalence** via self-composition and lockstep product alignment.
- Express 2-safety properties (monotonicity, non-interference, permutation invariance) naturally by instantiating `lhs` and `rhs` on two related inputs.
- Allow proved `defequiv` theorems to be invoked inside downstream proofs just like `deflemma`s (RFC-31).

### Non-Goals
- Automatic loop-alignment search across arbitrarily restructured control-flow graphs (e.g., loop tiling or vectorization—users align lockstep `letrec` loops explicitly or prove equivalence via a shared `defspec` bridge).
- Equivalence of programs with observable WASI I/O side effects (`println`, clock, filesystem); `defequiv` operates on `^pure` expressions and `^total`/`^pure` `defn`s.
- Probabilistic or differential-privacy relational properties.

---

## 2. Language Surface

### 2.1 `(defequiv ...)` Syntax

```clojure
(defequiv name [params...]
  (requires pre1 ...)
  (lhs expr1)
  (rhs expr2)
  (ensures [r1 r2] rel-post1 ...)
  (decreases m1 ...)   ;; optional; required for recursive `defequiv`
  proof-body...)       ;; optional; defaults to automatic SMT / product proof
```

- **`[params...]`:** Shared or paired input parameters (supports polymorphic type parameters and ghost types like `int`).
- **`(lhs expr1)` and `(rhs expr2)`:** Two pure expressions (commonly calls to two functions `(fast-fn x)` and `(ref-fn x)`, or two calls to the same function on different inputs `(f pub sec1)` and `(f pub sec2)`).
  - `expr1` and `expr2` do **not** have to share the same type when proving a relational abstraction `(ensures [r1 r2] (= (to-spec r1) r2))` (e.g., concrete `OrdMap` vs. abstract `Map` spec)!
  - When `(ensures ...)` is omitted, it defaults to `(ensures [r1 r2] (= r1 r2))` (requiring `expr1` and `expr2` to have identical types).
- **`(ensures [r1 r2] ...)`:** Relational postcondition binding `r1` to the result of `lhs` and `r2` to the result of `rhs`.
- **`proof-body...`:** Optional ghost proof block supporting `match`, `if`, `calc`, `assert-by`, `by-induction` (RFC-32), `reveal` (RFC-33), recursive calls to `name` (checked by RFC-29), and **lockstep loop alignment** `(sync-loops ...)` (Section 3.2).

### 2.2 Calling a Proved `defequiv` as a Lemma

Once verified, `(name args...)` may be invoked inside any `deflemma`, `assert-by`, or `defn` ghost statement—just like a `deflemma` (RFC-31):
1. Checks `(requires ...)` on `args...`.
2. Injects `(ensures [r1 := expr1[args], r2 := expr2[args]] ...)` into the current path condition `Γ`.
3. Completely erased before `src/lower/`.

---

## 3. Relational Verification Strategies (`src/verify/relational.rs`)

`src/verify/relational.rs` supports three escalating proof strategies—starting with the lightest-weight strategy that succeeds:

### 3.1 Strategy 1: Pure Self-Composition (Default for Straight-Line & Spec Functions)

When `lhs` and `rhs` are calls to `defspec`s, `^pure` `defn`s with contracts/unfolded definitions, or straight-line expressions:

1. Alpha-rename all internal temporaries and local bindings of `expr1` with suffix `_L` and `expr2` with suffix `_R` (disjoint namespaces).
2. Under shared precondition `Γ_pre = requires`, symbolically encode `r1 = encode_L(expr1)` and `r2 = encode_R(expr2)` into a single SMT query (standard **self-composition**).
3. Run any user `proof-body...` (e.g., `(by-induction xs)` or `(calc = ...)`) to enrich `Γ`.
4. Emit VC: `Γ ⊢ rel-post[r1, r2]`.

This handles algebraic equivalence (`sum-tr` vs `sum-rec`), monotonicity (`x1 <= x2 ==> f(x1) <= f(x2)`), and non-interference cleanly in one SMT query.

### 3.2 Strategy 2: Lockstep Product-Program Verification (`sync-loops`)

When `lhs` and `rhs` each execute a tail-recursive `letrec` loop (RFC-30) iterating in lockstep (e.g., two array scans, or a single function self-composed for non-interference on two inputs of the same length `n`), proving equivalence directly via a **relational loop invariant** `R(i_L, acc_L, i_R, acc_R)` avoids inventing a separate `defspec` summarizing the intermediate state:

```clojure
(defequiv sum-non-interference [^i64 n ^(array i64) pub ^(array i64) sec1 ^(array i64) sec2]
  (requires (= n (array-len pub))
            (= n (array-len sec1))
            (= n (array-len sec2)))
  (lhs (public-weighted-sum pub sec1))
  (rhs (public-weighted-sum pub sec2))
  (ensures [r1 r2] (= r1 r2))
  (sync-loops [loop_L loop_R]
    (invariant (= i_L i_R)
               (<= 0 i_L) (<= i_L n)
               (= acc_L acc_R))))
```

How `src/verify/relational.rs` builds the **product program** for `(sync-loops [f_L f_R] (invariant R))`:
1. **Lockstep entry VC:** Under `requires`, check `R` holds on the initial arguments passed to `f_L` and `f_R`.
2. **Synchronized exit condition check:** Under `R`, prove both loops exit on the exact same iteration (`exit_guard_L <=> exit_guard_R`) so neither loop runs ahead of the other.
3. **Lockstep inductive step VC:** Under `R ∧ ¬exit_guard_L ∧ ¬exit_guard_R`, symbolically step both loop bodies in parallel (renaming locals `_L` / `_R`) and prove `R` holds on the next recursive arguments `(next_args_L, next_args_R)`.
4. **Synchronized exit postcondition VC:** Under `R ∧ exit_guard_L ∧ exit_guard_R`, prove `rel-post(ret_L, ret_R)`.
5. **Termination:** Inherited from RFC-29/30 on `f_L` (and lockstep equivalence guarantees `f_R` terminates in the exact same number of steps).

### 3.3 Strategy 3: Recursive Relational Induction

When comparing two recursive `defn`s directly (without `sync-loops`), `(defequiv ...)` accepts `(decreases ...)` and recursive calls `(name ...)`—or `(by-induction ...)` (RFC-32)—using the exact same termination soundness guarantees as `deflemma`.

---

## 4. Compiler Module Impacts

1. **`src/ast.rs` & `src/parser.rs`:**
   - Add `TopLevel::DefEquiv(DefEquiv)` with `lhs`, `rhs`, `requires`, `ensures` (two result binders `[r1 r2]`), optional `decreases`, and optional `proof_body`.
   - Add `Expr::SyncLoops { lhs_loop, rhs_loop, invariants }` valid only inside `defequiv` proof bodies.
2. **`src/typecheck/infer.rs`:**
   - Typecheck `lhs` and `rhs` independently in pure/spec mode (allowing distinct types when `ensures` is explicit; unifying them when default equality `(= r1 r2)` is used).
   - Register `defequiv` in the ghost lemma namespace so it can be invoked as a proof hint (never as a runtime value).
3. **`src/verify/relational.rs` (new):**
   - Implements self-composition alpha-renaming (`_L` / `_R`), executable-`defn` body unfolding within relational VCs, and `sync-loops` product-program construction.
   - Integrates with `src/verify/termination.rs` for recursive `defequiv`s and `src/verify/proof.rs` for `by-induction`/`calc` inside proof bodies.
4. **`src/verify/erase.rs`:** Strips all `DefEquiv` declarations and calls before `src/lower/`—zero WasmGC impact.

---

## 5. End-to-End Example

```clojure
;; Run verification: wilo verify examples/equiv_sum.wilo
;; Run executable:   wilo run examples/equiv_sum.wilo

(deftype List [a]
  (Nil)
  (Cons a (List a)))

;; 1. Simple textbook recursive reference implementation
(defn ^total sum-rec [^(List i64) xs] -> i64
  (match xs
    [(Nil) 0]
    [(Cons h t) (+ h (sum-rec t))]))

;; 2. Optimized tail-recursive accumulator implementation (compiles to `return_call`)
(defn ^total sum-acc [^(List i64) xs ^i64 acc] -> i64
  (decreases xs)
  (match xs
    [(Nil) acc]
    [(Cons h t) (sum-acc t (+ acc h))]))

(defn ^total sum-fast [^(List i64) xs] -> i64
  (sum-acc xs 0))

;; 3. Relational equivalence proof (generalized over accumulator `acc`)
(defequiv sum-acc-equiv [^(List i64) xs ^i64 acc]
  (lhs (sum-acc xs acc))
  (rhs (+ acc (sum-rec xs)))
  (ensures [r1 r2] (= r1 r2))
  (decreases xs)
  (match xs
    [(Nil) nil]
    [(Cons h t) (sum-acc-equiv t (+ acc h))]))

(defequiv sum-fast-refines-rec [^(List i64) xs]
  (lhs (sum-fast xs))
  (rhs (sum-rec xs))
  (sum-acc-equiv xs 0))

;; 4. 2-safety monotonicity property of a pure function
(defn ^total clamp-nonneg [^i64 x] -> i64
  (if (< x 0) 0 x))

(defequiv clamp-monotone [^i64 x1 ^i64 x2]
  (requires (<= x1 x2))
  (lhs (clamp-nonneg x1))
  (rhs (clamp-nonneg x2))
  (ensures [r1 r2] (<= r1 r2)))

(defn main []
  (let [xs (Cons 10 (Cons 20 (Cons 30 (Nil))))]
    (assert (= (sum-fast xs) (sum-rec xs)))
    (assert (<= (clamp-nonneg -5) (clamp-nonneg 3)))
    (println "RFC36_OK")))
```

---

## 6. Verification Strategy

1. **Relational verification tests (`tests/verify_relational.rs`):**
   - Algorithmic refinement: `sum-fast` vs `sum-rec`, tail-recursive `list-rev-fast` vs naive `rev`, `binary-search` vs linear scan on sorted arrays.
   - 2-safety properties: monotonicity (`clamp-monotone`), idempotence (`(= (clamp-nonneg (clamp-nonneg x)) (clamp-nonneg x))`), and secret non-interference via `sync-loops`.
   - Using a proved `defequiv` as a hint inside a downstream `defn` or `deflemma`.
   - Negative tests:
     - Rejects false equivalence (e.g., off-by-one bug in `sum-fast`, or secret leaking into accumulator in non-interference check) with a concrete two-run counterexample (`x1`, `x2`, `r1`, `r2`).
     - Rejects non-synchronized `sync-loops` where `exit_guard_L` and `exit_guard_R` can disagree.
     - Rejects impure expressions (I/O) inside `lhs` or `rhs`, and non-terminating recursive `defequiv`.
2. **Codegen & runtime tests:**
   - Confirms `defequiv` emits zero WAT code and `sum-acc` still compiles to WasmGC `return_call`.
   - Runs `examples/equiv_sum.wilo` via `wasmtime` and asserts `RFC36_OK`.
