# RFC-34: Higher-Order Function Contracts and Closure Specifications

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-13 (`docs/rfcs/rfc-13.md`), RFC-14 (`docs/rfcs/rfc-14.md`), RFC-19 (`docs/rfcs/rfc-19.md`), RFC-27 (`docs/rfcs/rfc-27.md`)
- **Target:** Spec-level function contracts (`fn-spec`) and first-order defunctionalized `apply_fn` SMT encoding (`src/verify/ho.rs`) for higher-order combinators and closures with zero WasmGC `$clo_N` runtime overhead

---

## 1. Summary

Wilo is a functional language whose standard library relies heavily on higher-order combinators: `array-init`, `vec-fold`, `ordmap-fold`, `hashmap-fold`, `hashmap-map-values`, and user-defined `map` / `filter` / `fold`. At runtime, closures compile via monomorphization to unboxed WasmGC subtype structs `(sub final $clo_N (struct (field $code (ref $fn_N)) (field $cap_0 ...) ...))` with zero boxing.

However, first-order SMT solvers (Z3, cvc5) do not natively reason about arbitrary higher-order functions with preconditions, postconditions, and lexical captures. Without higher-order contracts, verifying `array-init` or `hashmap-map-values` requires either inlining every call site (breaking modular verification) or leaving combinators unverified.

RFC-34 introduces higher-order specification and verification in **`src/verify/ho.rs`**:

1. **Function contract annotations (`fn-spec`):** Attach `(requires ...)` and `(ensures [r] ...)` specifications to function-typed parameters and closure expressions, plus pure spec-level predicates `(call-requires f args...)` and `(call-ensures f args... res)` for writing polymorphic combinator contracts (like `map`, `filter`, `fold`, `array-init`).
2. **First-order SMT encoding (`apply_fn` / `req_fn` / `ens_fn`):** Encodes closure values as first-order SMT terms of sort `Fn_<sig>` with uninterpreted relation/application symbols `apply_fn_<sig>`, `req_fn_<sig>`, and `ens_fn_<sig>`.
3. **Immutable capture modeling:** Because every captured variable in a Wilo closure is strictly immutable (except `bytes-builder`, rejected in pure closure specs), each concrete lambda `(fn [x] ...)` capturing `(c1, ..., ck)` is modeled logically as an algebraic constructor `Clo_L(c1, ..., ck)` whose defining axiom binds its `req_fn`, `ens_fn`, and (for `^pure` lambdas) exact `apply_fn` result!
4. **Zero runtime overhead:** All `fn-spec` clauses and logical closure models are erased before `src/lower/`, leaving WasmGC `$clo_N` struct layouts, `call_ref`, and `return_call_ref` completely unchanged.

### Goals
- Modularly specify and verify `array-init`, `map`, `filter`, `fold`, `vec-fold`, `ordmap-fold`, and `hashmap-map-values` once, independent of callers.
- Verify callers that pass concrete lambdas (with or without captured variables) or top-level `defn` references into higher-order combinators.
- Keep the SMT encoding strictly **first-order** (pure SMT-LIB2 `AUFLIA`/`ADT`, no higher-order SMT extensions required), staying compatible with both Z3 and cvc5.
- Preserve 100% zero runtime cost on WasmGC `$clo_N` closures.

### Non-Goals
- General impredicative higher-order logic or self-referential closures stored inside mutable state (Landin's knot is already impossible in pure immutable Wilo).
- Framing heap mutation inside stateful closures (only `^pure` / side-effect-free closures carry `apply_fn` equalities; effectful closures like `for-each` with `println` use `req_fn`/`ens_fn` without functional extensionality).
- Proving termination of recursion *through* arbitrary unknown closure parameters without an explicit measure bound.

---

## 2. Language Surface

### 2.1 Spec-Level Predicates on Function Values

For any function value `f : (fn [T1 ... Tn] R)`, RFC-34 adds three built-in specification operators usable inside `requires`, `ensures`, `invariant`, and `defspec`:

| Spec Form | Type | Meaning |
| :--- | :--- | :--- |
| `(call-requires f a1 ... an)` | `bool` | Precondition of closure `f` holds on arguments `a1 ... an` |
| `(call-ensures f a1 ... an r)` | `bool` | Postcondition of closure `f` relates arguments `a1 ... an` to return value `r` |
| `(call-pure f a1 ... an)` | `R` | Mathematical result of invoking `^pure` closure `f` on `a1 ... an` (valid only when `f` is `^pure` and `(call-requires f a1 ... an)` holds) |

### 2.2 Named Function Contracts (`fn-spec`)

To make common higher-order contracts concise (avoiding nested `call-requires` / `call-ensures` boilerplate), `(fn-spec ...)` provides a contract-refinement shorthand on function parameters or inline lambdas:

```clojure
;; Specifying `array-init` (built-in contract in std verify prelude)
(defcontract array-init [^i64 n ^(fn [i64] a) f] -> (array a)
  (requires (>= n 0)
            (forall [^i64 i]
              (==> (and (<= 0 i) (< i n))
                   (call-requires f i))))
  (ensures [res]
    (and (= (array-len res) n)
         (forall [^i64 i]
           (:pattern (array-get res i))
           (==> (and (<= 0 i) (< i n))
                (call-ensures f i (array-get res i)))))))
```

And concrete lambdas may optionally carry inline `(fn-spec ...)` (or `(requires ...)` / `(ensures [r] ...)`) clauses:

```clojure
(let [scale 10]
  (array-init 5
    (fn [^i64 i] -> i64
      (requires (<= 0 i))
      (ensures [r] (= r (* i scale)))
      (* i scale))))
```

For simple `^pure` lambdas without explicit `(requires ...)`/`(ensures ...)`, `src/verify/ho.rs` **automatically synthesizes** the lambda's exact logical contract (`req = true`, `ens(x, r) <=> r = body[x]`), so callers passing `(fn [i] (* i 10))` need zero extra annotations!

### 2.3 Higher-Order Fold Invariant Pattern

To specify `fold` / `vec-fold` / `ordmap-fold` / `hashmap-fold` cleanly, callers pass a ghost accumulator invariant (or use a `defspec` fold predicate):

```clojure
(defn ^total array-fold [f init a]
  (requires
    (forall [^i64 i acc]
      (==> (and (<= 0 i) (< i (array-len a)))
           (call-requires f acc (array-get a i)))))
  (ensures [res]
    (==> (pure-fn? f)
         (= res (fold-spec f init a (array-len a)))))
  (let [n (array-len a)]
    (letrec [go (fn [^i64 i acc]
                  (invariant (<= 0 i) (<= i n))
                  (invariant (==> (pure-fn? f)
                                  (= acc (fold-spec f init a i))))
                  (ensures [r]
                    (==> (pure-fn? f)
                         (= r (fold-spec f init a n))))
                  (decreases (- n i))
                  (if (= i n)
                    acc
                    (go (+ i 1) (f acc (array-get a i)))))]
      (go 0 init))))
```

---

## 3. First-Order SMT Encoding (`src/verify/ho.rs`)

### 3.1 Closure Sort & Uninterpreted Operations

For each concrete monomorphized/verified function signature `S = (T1, ..., Tn) -> R` used in a VC, `src/verify/ho.rs` declares an uninterpreted SMT sort and three first-order symbols:

```smt2
(declare-sort Fn_S 0)
(declare-fun req_S   (Fn_S T1 ... Tn) Bool)
(declare-fun ens_S   (Fn_S T1 ... Tn R) Bool)
(declare-fun apply_S (Fn_S T1 ... Tn) R)
```

With the **soundness coupling axiom** connecting `apply_S` to `req_S` and `ens_S` for pure functions:

```smt2
(assert
  (forall ((f Fn_S) (x1 T1) ... (xn Tn))
    (! (=> (req_S f x1 ... xn)
           (ens_S f x1 ... xn (apply_S f x1 ... xn)))
       :pattern ((apply_S f x1 ... xn))
       :qid |wilo:ho:coupling_S|)))
```

### 3.2 Modeling Concrete Lambdas & Captured Immutable Variables

Suppose lambda `L` appears at source site `site_42` with captured immutable variables `(c1 : C1, ..., ck : Ck)` and body `e(x1, ..., xn)` (after verifying `L`'s body against its own `(requires P_L)` and `(ensures [r] Q_L)`):

1. **Declare a closure constructor:**
   ```smt2
   (declare-fun mk_clo_L (C1 ... Ck) Fn_S)
   ```
2. **Emit scoped specification axioms for `mk_clo_L`:**
   ```smt2
   ;; Precondition axiom
   (assert
     (forall ((c1 C1) ... (ck Ck) (x1 T1) ... (xn Tn))
       (! (= (req_S (mk_clo_L c1 ... ck) x1 ... xn)
             <P_L[c1..ck, x1..xn]>)
          :pattern ((req_S (mk_clo_L c1 ... ck) x1 ... xn)))))

   ;; Postcondition axiom
   (assert
     (forall ((c1 C1) ... (ck Ck) (x1 T1) ... (xn Tn) (r R))
       (! (=> (and <P_L> (ens_S (mk_clo_L c1 ... ck) x1 ... xn r))
              <Q_L[c1..ck, x1..xn, r]>)
          :pattern ((ens_S (mk_clo_L c1 ... ck) x1 ... xn r)))))

   ;; Exact evaluation axiom (only when lambda L is `^pure` and non-recursive)
   (assert
     (forall ((c1 C1) ... (ck Ck) (x1 T1) ... (xn Tn))
       (! (=> <P_L>
              (= (apply_S (mk_clo_L c1 ... ck) x1 ... xn)
                 <encode(e)[c1..ck, x1..xn]>))
          :pattern ((apply_S (mk_clo_L c1 ... ck) x1 ... xn)))))
   ```
3. **Top-level `defn` passed as a first-class value:** Handled identically as a zero-capture closure `mk_clo_defn` whose `req_S`/`ens_S` reflect the `defn`'s own `(requires ...)` and `(ensures ...)`.

### 3.3 Calling an Unknown Function Parameter `f`

At an indirect call `(f a1 ... an)` inside `vcgen.rs`:
1. Emit VC: `Γ ⊢ (req_S f a1 ... an)`.
2. Bind call result `res`:
   - If `f` is `^pure`, bind `res = (apply_S f a1 ... an)` (which automatically carries `(ens_S f a1 ... an res)` via the coupling axiom).
   - If `f` may be impure, bind a fresh SMT constant `res` and assume `(ens_S f a1 ... an res)`.

### 3.4 Capturing `bytes-builder`
If a closure captures a mutable `bytes-builder` (RFC-8), `src/verify/ho.rs` marks the closure non-pure (`apply_S` axiom suppressed) and emits diagnostic `E-HO-004` if used where a pure `fn-spec` is required.

---

## 4. Compiler Module Impacts

1. **`src/ast.rs` & `src/parser.rs`:**
   - Allow optional `(requires ...)` / `(ensures [r] ...)` clauses on anonymous `(fn [...] ...)`.
   - Add `(fn-spec ...)` parameter contract syntax and spec built-ins `call-requires`, `call-ensures`, `call-pure`, `pure-fn?`.
2. **`src/typecheck/infer.rs`:** Typecheck `fn-spec` and `call-requires`/`call-ensures`/`call-pure` in spec mode, checking argument arity and types against the function's inferred `Type::Fn` signature.
3. **`src/verify/ho.rs` (new):**
   - Extracts captured free variables for each lambda (matching `src/lower/` capture analysis).
   - Verifies each lambda body against its explicit or synthesized contract under the enclosing immutable path condition `Γ_outer`.
   - Emits `Fn_S`, `req_S`, `ens_S`, `apply_S`, and `mk_clo_L` axioms to `src/verify/smt/`.
4. **`src/verify/vcgen.rs`:** Lower indirect calls `(f args...)` to `req_S` VCs and `ens_S`/`apply_S` result bindings.
5. **`src/verify/erase.rs`:** Strip all lambda contracts and `fn-spec` annotations before `src/lower/` so `$clo_N` WasmGC codegen is untouched.

---

## 5. End-to-End Example

```clojure
;; Run verification: wilo verify examples/ho_map_verified.wilo
;; Run executable:   wilo run examples/ho_map_verified.wilo

(defn ^total array-map [^(fn [a] b) f ^(array a) xs] -> (array b)
  (requires
    (forall [^i64 i]
      (==> (and (<= 0 i) (< i (array-len xs)))
           (call-requires f (array-get xs i)))))
  (ensures [res]
    (and (= (array-len res) (array-len xs))
         (forall [^i64 i]
           (:pattern (array-get res i))
           (==> (and (<= 0 i) (< i (array-len xs)))
                (call-ensures f (array-get xs i) (array-get res i))))))
  (array-init (array-len xs)
    (fn [^i64 i]
      (requires (<= 0 i) (< i (array-len xs)))
      (ensures [r] (call-ensures f (array-get xs i) r))
      (f (array-get xs i)))))

(defn ^total scale-positive [^(array i64) xs ^i64 factor] -> (array i64)
  (requires (> factor 0)
            (forall [^i64 i]
              (:pattern (array-get xs i))
              (==> (and (<= 0 i) (< i (array-len xs)))
                   (> (array-get xs i) 0))))
  (ensures [res]
    (and (= (array-len res) (array-len xs))
         (forall [^i64 i]
           (:pattern (array-get res i))
           (==> (and (<= 0 i) (< i (array-len xs)))
                (and (= (array-get res i) (* (array-get xs i) factor))
                     (> (array-get res i) 0))))))
  ;; Concrete lambda captures immutable `factor`; contract is synthesized automatically
  (array-map (fn [^i64 x] (* x factor)) xs))

(defn main []
  (let [ys (scale-positive (array 1 2 3) 10)]
    (assert (= (array-get ys 0) 10))
    (assert (= (array-get ys 2) 30))
    (println "RFC34_OK")))
```

---

## 6. Verification Strategy

1. **Higher-order verification tests (`tests/verify_ho.rs`):**
   - Verifies `array-map`, `array-filter`, `array-fold`, `vec-fold`, `ordmap-fold`, and `hashmap-map-values`.
   - Verifies lambdas capturing 0, 1, and multiple immutable outer variables (including nested closures).
   - Verifies passing a top-level `defn` (with non-trivial `(requires ...)`) as a first-class callback checks the `defn`'s precondition at the combinator call site.
   - Negative tests:
     - Rejects passing a callback whose precondition is stronger than what the combinator guarantees (e.g., passing `(fn [x] (/ 100 x))` without guaranteeing `x != 0`).
     - Rejects a combinator calling `f` on an argument not covered by its `requires`.
     - Rejects capturing a mutable `bytes-builder` inside a `^pure` closure spec (`E-HO-004`).
2. **Codegen invariance & runtime tests:**
   - Confirms `$clo_N` and `$fn_N` WasmGC types in emitted `.wat` are unchanged by `fn-spec` annotations.
   - Runs `examples/ho_map_verified.wilo` via `wasmtime` and asserts `RFC34_OK`.
