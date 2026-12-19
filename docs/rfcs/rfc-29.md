# RFC-29: Termination Checking and Well-Founded `decreases` Measures (Including Mutual SCCs)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-13 (`docs/rfcs/rfc-13.md`), RFC-15 (`docs/rfcs/rfc-15.md`), RFC-19 (`docs/rfcs/rfc-19.md`), RFC-22 (`docs/rfcs/rfc-22.md`)
- **Target:** Termination analysis (`src/verify/termination.rs`) checking `(decreases ...)` measures with lexicographic well-founded orderings, default ADT structural inference, mutual SCC recursion (via `src/typecheck/scc.rs`), and `^total` enforcement

---

## 1. Summary

Partial correctness (RFC-14, RFC-19) guarantees that *if* a function returns, its postcondition holds—but a non-terminating recursive `defn`, `defspec`, or `letrec` can vacuous-pass any postcondition, and an ill-founded recursive `defspec` axiom can introduce logical unsoundness (`(defspec bad [^i64 x] -> i64 (+ 1 (bad x)))` implies `0 = 1`) into the SMT context.

RFC-29 introduces **termination checking** in `src/verify/termination.rs` built around explicit and inferred `(decreases e1 e2 ...)` clauses:

1. **Well-founded measure domains:** Non-negative mathematical integers (`int`) and signed fixed-width integers (`i64`, `i32`), booleans (`false < true`), and structural ADT subterms (`<subterm` encoded via SMT datatype size/subterm relations from RFC-22).
2. **Lexicographic tuples:** `(decreases m1 m2 ... mk)` supports multi-component termination arguments (Ackermann, binary search bounds, mutual recursion rank discriminators) via strict lexicographic order `≺_lex`.
3. **Automatic default inference:** Simple single-function structural recursion over a single ADT parameter (`List`, `Tree`, `OrdMap`, `HashNode`) or a single decreasing non-negative integer parameter does not require boilerplate `(decreases ...)` annotations.
4. **Mutual recursion across SCCs:** Reuses Tarjan's strongly connected component decomposition from `src/typecheck/scc.rs` so every call edge `(f → g)` within the same SCC must strictly decrease a compatible measure tuple.
5. **Total functions & spec soundness:** Every `defspec` (RFC-16) and every `^total` `defn` (RFC-13) **must** pass termination checking. Partial `defn`s without `^total` are checked only when they declare `(decreases ...)` or when `wilo verify --require-termination` is enabled.

### Goals
- Guarantee soundness of recursive `defspec` axioms and recursive proof lemmas (RFC-31) before emitting defining equations to the SMT solver.
- Prove termination for `^total` functions on all inputs satisfying their `(requires ...)` preconditions.
- Handle both self-recursion and arbitrarily large mutual-recursion SCCs uniformly using `src/typecheck/scc.rs`.
- Keep all `(decreases ...)` clauses strictly ghost/verification-only, erased before `src/lower/` with zero impact on WasmGC codegen or tail-call optimization.

### Non-Goals
- Automatic synthesis of non-trivial polynomial or Ackermann-style ranking functions (users write explicit `(decreases ...)`).
- Termination of higher-order recursion via arbitrary unannotated closures (addressed via RFC-34 higher-order contracts; in RFC-29, calling a higher-order parameter does not form a static SCC edge unless bounded).
- Coinductive productivity or infinite streams (Wilo is strict call-by-value with finite WasmGC heap structures).

---

## 2. Language Surface

### 2.1 `(decreases ...)` Clause Syntax

A `(decreases e1 e2 ... ek)` clause (with `k >= 1`) may appear in the contract header of `defn`, `defspec`, and `letrec` bindings (RFC-30), after `(requires ...)` and `(ensures ...)` (order among contract clauses is flexible, matching RFC-14):

```clojure
(defn ^total ack [^i64 m ^i64 n] -> i64
  (requires (>= m 0) (>= n 0))
  (ensures [res] (>= res 0))
  (decreases m n)
  (if (= m 0)
    (+ n 1)
    (if (= n 0)
      (ack (- m 1) 1)
      (ack (- m 1) (ack m (- n 1))))))
```

- Each measure expression `ei` is typechecked in **spec/ghost mode** (RFC-15, RFC-16): it may reference parameters, `int` expressions, `defspec` functions (from strictly earlier SCCs), and `^pure` functions, and must be free of runtime side effects.
- `(decreases)` with zero expressions is a parse error.
- Multiple `(decreases ...)` clauses on the same function are a compile error (combine them into one lexicographic tuple).

### 2.2 Supported Measure Types & Well-Founded Orders

| Measure Type | Lower Bound (Well-Foundedness) | Strict Decrease Condition (`a' ≺ a`) | SMT-LIB2 Encoding |
| :--- | :--- | :--- | :--- |
| `int` | `a >= 0` | `0 <= a' /\ a' < a` | `(and (>= a' 0) (< a' a))` |
| `i64` / `i32` | `to_int(a) >= 0` | `0 <= to_int(a') /\ to_int(a') < to_int(a)` | Same in `Int` sort (no wrap-around) |
| `bool` | Always bounded | `a' = false /\ a = true` | `(and (not a') a)` |
| Algebraic data type `D` (RFC-22) | Always finite (strict WasmGC tree) | `a'` is a proper structural subterm of `a` | `(< (dt_size_D a') (dt_size_D a))` (with syntactic subterm fast-path) |
| Tuple `(tuple T1 ... Tn)` | Component-wise | Flattened lexicographically | Expanded into tuple elements |

*Why `dt_size_D` plus syntactic subterm tracking?* For every `deftype` `D` (RFC-22), `src/verify/smt/` emits a non-negative structural size function `(dt_size_D x) -> Int` defined by:
- Nullary constructors: `dt_size_D(C) = 1`
- Constructor `C(f1, ..., fn)`: `dt_size_D(C(f1, ..., fn)) = 1 + sum_{i where fi has recursive type in D's type SCC} dt_size(fi)`

Because every Wilo `deftype` value is constructed strictly bottom-up on the WasmGC heap without cyclic value knots, `dt_size_D(x) >= 1` for all values `x : D`. Thus `dt_size_D(x') < dt_size_D(x)` is a genuine well-founded order on `Int` that also works smoothly when values flow through helper `let` bindings, `match` destructuring, or mutually recursive ADTs (e.g., `Expr` and `Stmt`).

*Why not signed two's-complement bitvector `<` directly?* In `i64`, `(- i64::MIN 1)` wraps to `i64::MAX`, which would break well-foundedness if not bounded. Requiring `0 <= a'` in mathematical `int` (combined with RFC-20 overflow checks or explicit non-negativity) guarantees termination even under signed integer semantics.

### 2.3 Lexicographic Comparison Rule

Given caller measure tuple `(m1, ..., mk)` and callee measure tuple `(m1', ..., mk')` of equal arity `k` and pairwise identical measure sorts, the lexicographic decrease obligation `M' ≺_lex M` is:

```text
M' ≺_lex M  :=  ∨_{i=1..k} ( (∧_{j=1..i-1} m_j' = m_j) ∧ (m_i' ≺_i m_i) )
```

Plus well-foundedness: for every integer component `m_i` that participates in a strict decrease at any recursive call site (or conservatively, at every position `i` where `m_i'` is compared strictly), `m_i' >= 0` is already enforced by `≺_i`, and on entry `m_i >= 0` is checked when `m_i` is used directly as the decreasing coordinate.

*Shorthand for heterogeneous mutual SCCs:* If two mutually recursive functions `f` and `g` have different measure arities, the compiler rejects the SCC unless the shorter tuple is explicitly padded (e.g., `(decreases n 1)` on `f` and `(decreases n 0)` on `g`, or `(decreases x true)` / `(decreases x false)`), keeping every pair of measures in an SCC type-identical at every coordinate.

---

## 3. Default Measure Inference & Mutual SCC Analysis

### 3.1 Reusing `src/typecheck/scc.rs`

Wilo already computes top-level `defn` SCCs in topological callee-before-caller order using Tarjan's algorithm (`src/typecheck/scc.rs`). RFC-29 generalizes `tarjan_sccs` (already `pub(super)` and graph-generic) to operate over the unified verification call graph containing `defn`, `defspec`, and `deflemma` (RFC-31):

- **Non-recursive singleton SCC `[f]` (no self-edge):** Trivially terminating; no `(decreases ...)` required.
- **Self-recursive singleton SCC `[f]`:** Requires a `(decreases ...)` clause (explicit or inferred).
- **Mutually recursive SCC `[f1, ..., fm]` (`m >= 2`):** Every function `fi` in the SCC must have a `(decreases ...)` clause with identical tuple length and component types (or qualify for mutual structural default inference below).

### 3.2 Automatic Default Measure Inference

To avoid annotating every textbook recursive function, `src/verify/termination.rs` infers a default `(decreases ...)` when none is written:

1. **Single-function ADT default:** For a self-recursive function `f(p1, ..., pn)`, find the first parameter `pi` of an inductive `deftype` whose value is matched (`match pi ...`) and strictly destructured at every self-recursive call site. If unique (or unambiguously the first matching parameter), synthesize `(decreases pi)`.
2. **Single-function integer default:** If no ADT parameter qualifies, find the first `int`/`i64`/`i32` parameter `pi` that appears in `(requires (>= pi 0))` (or is guarded by `(if (<= pi 0) ...)` before all recursive calls) and synthesize `(decreases pi)`.
3. **Mutual SCC default:** If all functions in an SCC share a single parameter of the same inductive type SCC (e.g., mutually recursive `eval-expr` / `eval-stmt`) and no function passes the scrutinee unchanged across an SCC edge, synthesize `(decreases p_adt)` for each function. Otherwise, emit diagnostic `E-TERM-001` asking for an explicit `(decreases ...)` tuple (suggesting a tie-breaker rank coordinate like `(decreases n 1)` / `(decreases n 0)`).

Every inferred measure is recorded on `VerifyIR` and displayed in `wilo verify --explain` / `--emit-smt2` so users can inspect or override it explicitly.

---

## 4. Verification Condition Generation

At every call site `(g arg1 ... argm)` inside the body of `f(p1, ..., pn)` where `f` and `g` belong to the same SCC (under accumulated path condition `Γ` from `requires`, `if`, `match`, and `let` bindings):

1. Evaluate caller entry measure `M_f = (m1, ..., mk)` in `f`'s parameter environment.
2. Evaluate callee measure `M_g' = (m1', ..., mk')` by substituting `g`'s formal parameters with `(arg1, ..., argm)`.
3. Emit a dedicated termination verification condition `VC_term(f -> g @ span)`:
   ```smt2
   ;; Under path condition Γ (requires of f + branch guards + prior postconditions):
   (assert (not (lex_lt M_g' M_f)))
   (check-sat) ;; expect unsat
   ```
4. **Order of checks for nested calls:** For nested recursive calls such as `(ack (- m 1) (ack m (- n 1)))`, `vcgen.rs` checks termination of the inner call `(ack m (- n 1))` first, then assumes `ack`'s postcondition `(>= inner_res 0)` before checking both the precondition and termination of the outer call `(ack (- m 1) inner_res)`.
5. **Non-terminating paths:** Inside unreachable branches (where `Γ` is already unsatisfiable, e.g., `(assert false)` after an impossible case), `VC_term` holds vacuously.

### Soundness Interaction with `defspec` Fuel (RFC-16, RFC-26)
- Only **after** every function in a `defspec` SCC passes termination checking are its defining equations emitted as guarded SMT axioms.
- If termination checking fails for any function in a `defspec` SCC, verification aborts for that SCC and withholds its defining axioms from downstream VCs so an unsound axiom cannot make downstream proofs spuriously pass.

---

## 5. Compiler Module Impacts

1. **`src/ast.rs` & `src/parser.rs`:** Add `decreases: Option<Vec<Spanned<Expr>>>` to `Defn`, `DefSpec`, and `LetRecBinding`.
2. **`src/typecheck/scc.rs`:** Expose `pub(crate) fn tarjan_sccs(...)` so `src/verify/termination.rs` reuses the exact same SCC engine without duplicating graph code.
3. **`src/typecheck/infer.rs`:** Typecheck `(decreases ...)` expressions in spec mode (allowing `int` and `defspec` calls) and verify each component has a valid well-founded measure type (`int`, `i64`, `i32`, `bool`, inductive `deftype`, or tuple thereof).
4. **`src/verify/termination.rs` (new):**
   - Computes verification SCCs over `defn` / `defspec` / `deflemma`.
   - Runs default measure inference and validates cross-SCC measure tuple compatibility.
   - Generates `TerminationVC` items fed into `src/verify/vcgen.rs` and `src/verify/smt/`.
5. **`src/verify/smt/`:** Emit `dt_size_<T>` axioms for inductive `deftype`s referenced in `(decreases ...)` clauses.
6. **`src/lower/`:** Completely ignores `decreases` clauses—zero WasmGC codegen impact.

---

## 6. End-to-End Example

```clojure
;; Run verification: wilo verify examples/mutual_term.wilo
;; Run executable:   wilo run examples/mutual_term.wilo

(deftype List [a]
  (Nil)
  (Cons a (List a)))

;; Default structural measure `(decreases xs)` is inferred automatically.
(defn ^total list-len [xs] -> i64
  (ensures [res] (>= res 0))
  (match xs
    [(Nil) 0]
    [(Cons _ tail) (+ 1 (list-len tail))]))

;; Mutual recursion across an SCC with a lexicographic tie-breaker rank.
;; Notice `is-odd` calls `is-even` with the *same* `n` when checking parity via
;; a shared helper, or decreases `n` directly. Here we use `(decreases n 1)` vs `(decreases n 0)`.
(defn ^total even-step [^i64 n] -> bool
  (requires (>= n 0))
  (decreases n 1)
  (if (= n 0)
    true
    (odd-step n)))

(defn ^total odd-step [^i64 n] -> bool
  (requires (> n 0))
  (decreases n 0)
  (if (= n 1)
    false
    (even-step (- n 2))))

(defn main []
  (assert (= (list-len (Cons 1 (Cons 2 (Nil)))) 2))
  (assert (even-step 10))
  (assert (not (even-step 9)))
  (println "RFC29_OK"))
```

- In `even-step` → `odd-step`: `(n, 0) ≺_lex (n, 1)` holds because `n = n` and `0 < 1` with `0 >= 0`.
- In `odd-step` → `even-step`: `(n - 2, 1) ≺_lex (n, 0)` holds because `n > 1` implies `0 <= n - 2 < n`.

---

## 7. Verification Strategy

1. **Unit & diagnostic tests (`src/verify/termination.rs`, `tests/verify_termination.rs`):**
   - Accepts Ackermann `(decreases m n)`, binary search `(decreases (- hi lo))`, `bool` flip measures, and mutual SCC rank tuples.
   - Accepts unannotated structural recursion on `List`, binary `Tree`, and mutually recursive `Expr`/`Stmt` ADTs via default inference.
   - Rejects non-decreasing calls (e.g., `f(n)` calling `f(n)` or `f(n + 1)`), potentially negative measures (missing `(requires (>= n 0))`), mismatched arity/types across a mutual SCC, and `^total` functions with diverging loops.
   - Verifies unsound recursive `defspec`s fail termination and do not leak axioms into subsequent VCs.
2. **SMT golden tests (`--emit-smt2`):**
   - Verifies `dt_size_<T>` definitions and lexicographic `VC_term` assertions match expected SMT-LIB2 output.
3. **Codegen & runtime tests:**
   - Confirms `wilo build` emits identical `.wat` with and without `(decreases ...)` annotations, preserving `return_call` on tail-recursive functions, and `examples/mutual_term.wilo` prints `RFC29_OK` in `wasmtime`.
