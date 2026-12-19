# RFC-16: Specification Functions (`defspec`) and Erased Ghost Code (`ghost`, `let-ghost`)

- **Status:** Implemented
- **Date:** 2026-12-19
- **Depends on:** RFC-13 (`docs/rfcs/rfc-13.md`), RFC-14 (`docs/rfcs/rfc-14.md`), RFC-15 (`docs/rfcs/rfc-15.md`)
- **Target:** Top-level `(defspec ...)` specification functions, erased `(ghost ...)` / `(let-ghost ...)` expressions and `^(ghost T)` params/fields, non-interference checking in `src/verify/spec_check.rs`, and complete erasure in `src/verify/erase.rs`

---

## 1. Summary

Complex specifications—such as "this array is sorted", "this tree is a valid BST", or "the sum of elements equals the running total"—cannot be written cleanly inline inside every `requires` and `ensures` clause. Likewise, verifying efficient algorithms often requires **ghost state** (auxiliary mathematical values such as an exact `int` counter, a history snapshot, or a witness index) that exists purely for the proof and must have **zero runtime cost**.

RFC-16 introduces:
1. **Top-level specification functions (`defspec`):** Pure mathematical functions `(defspec name [params] -> RetType body)` that may use `int`, quantifiers (`forall`/`exists`), `==>`, `<=>`, `match`, and structural recursion, and live exclusively in `ExprContext::Spec`.
2. **Ghost expressions & bindings:** `(ghost expr)` for proof-only computations/lemma invocations, `(let-ghost [x e ...] body ...)` for ghost local bindings, and `^(ghost T)` annotations on `defn`/`fn` parameters and `defrecord`/`deftype` fields.
3. **Strict non-interference (`src/verify/spec_check.rs`):** Statically proves that ghost values can never influence runtime control flow, runtime return values, or observable I/O effects.
4. **Complete erasure (`src/verify/erase.rs`):** Strips every `defspec`, `ghost`, `let-ghost`, and `^(ghost T)` parameter/field before `src/lower/`, guaranteeing byte-for-byte identical `.wat` output.

### Goals (Milestone 16)
- Allow reusable, polymorphic `defspec` predicates and mathematical helper functions checked by Wilo's existing Rank-1 HM typechecker and SCC solver.
- Guarantee **simulation equivalence** between ghost-instrumented semantics and erased WasmGC execution via a simple syntactic + type-directed non-interference discipline.
- Preserve tail-call position across `(let-ghost [...] body)` after erasure and leverage Wilo's existing `unit` elision for `(ghost expr)`.

### Non-Goals (Deferred to Future RFCs)
- Proof-only `deflemma` functions with `assert-by` / `calc` proof blocks (Phase 3).
- Fuel-bounded recursive `defspec` unfolding and `opaque`/`reveal` controls for SMT (Phases 2–3).
- Mutable ghost state or linear ghost tokens (Phase 4).

---

## 2. Top-Level Specification Functions (`defspec`)

### 2.1 Surface Syntax

```clojure
(defspec sorted-range? [^ (array i64) xs ^i64 lo ^i64 hi] -> bool
  (forall [^i64 i ^i64 j]
    (==> (and (<= lo i) (< i j) (< j hi))
         (<= (array-get xs i) (array-get xs j)))))

(defspec list-sum [^ (List i64) xs] -> int
  (match xs
    [(Nil) 0]
    [(Cons h t) (+ (i64->int h) (list-sum t))]))
```

- `defspec` is a top-level form alongside `defn`, `defrecord`, and `deftype` (in `src/ast.rs`, `Program.specs: Vec<DefSpec>`).
- Return type `-> RetType` is **required** on `defspec` (preventing ambiguous recursive spec return types and ensuring clear SMT signatures in Phase 2).
- `defspec` names share the top-level namespace with `defn` and built-ins (redefining a `defn`, `defspec`, or built-in name is a compile error).
- **Body rules:**
  - Evaluated strictly in `ExprContext::Spec`: may use `int`, `==>`, `<=>`, `forall`, `exists`, `match`, `if`, `let`, `letrec`, tuples, records, ADTs, other `defspec`s, and any `^pure` (or inferred `Effect <= PurePartial`) `defn`.
  - May **not** call any `Effectful` function or built-in.
  - May **not** be called from `ExprContext::Runtime` (calling a `defspec` from normal runtime code is rejected by `src/verify/spec_check.rs`).
- `defspec` definitions are typechecked in the same SCC pipeline as `defn` (polymorphic `defspec`s are supported via Rank-1 HM generalization; polymorphic recursion remains disallowed, matching `defn`).

---

## 3. Ghost Expressions, Bindings, Parameters, and Fields

### 3.1 Surface Forms

1. **`(ghost expr)`:**
   - Evaluates `expr` in `ExprContext::Spec`.
   - Has type `Type::Ghost(Box<T>)` (or `unit` when used as a discarded statement inside a `do` / body sequence, e.g., future lemma calls `(ghost (sorted-lemma xs))`).
2. **`(let-ghost [x1 e1 x2 e2 ...] body ...)`:**
   - Each binding `ei` is evaluated in `ExprContext::Spec` and binds `xi` as a **ghost local** (`GhostLocal`) in scope for subsequent `let-ghost` bindings, `ghost` expressions, and contracts/assertions inside `body`.
   - `body ...` executes in the enclosing context (`Runtime` or `Spec`) and determines the expression's result type.
   - An empty binding vector `(let-ghost [] body ...)` is permitted (desugars cleanly to `body ...`).
3. **`^(ghost T)` parameters on `defn` / `fn`:**
   ```clojure
   (defn ^total fast-sum [^ (array i64) xs ^i64 i ^i64 acc ^(ghost int) prefix-sum] -> i64
     (requires
       (<= 0 i)
       (<= i (array-len xs))
       (= (i64->int acc) prefix-sum))
     (if (= i (array-len xs))
       acc
       (fast-sum xs (+ i 1) (+ acc (array-get xs i))
                 (ghost (+ prefix-sum (i64->int (array-get xs i)))))))
   ```
   - At every call site of a function whose `k`-th parameter is `^(ghost T)`, the `k`-th argument is typechecked in `ExprContext::Spec` (accepting either a `(ghost e)` expression or any `Spec` expression of type `T` when the callee signature is directly known).
4. **`^(ghost T)` fields on `defrecord` and `deftype`:**
   ```clojure
   (defrecord BoundedCounter
     [^i64 count
      ^(ghost int) total-increments])
   ```
   - Ghost fields are passed at constructor sites in `ExprContext::Spec` and accessible via `(get r field)` or `match` pattern destructuring **only** as ghost bindings.
   - A record whose *only* fields are ghost fields is permitted in `Spec` contexts; in `Runtime` contexts it erases to a zero-field record (valid in WasmGC as an empty `(struct)`).

### 3.2 AST & Type System Impact

- `src/ast.rs`:
  - `DefSpec { name, params, ret_ty, body, span }` and `Program.specs: Vec<DefSpec>`.
  - `Param.is_ghost: bool`, `RecordField.is_ghost: bool`, `VariantField { ty: TypeExpr, is_ghost: bool }`.
  - `Expr::Ghost(Box<Spanned<Expr>>)` and `Expr::LetGhost { bindings: Vec<LetBinding>, body: Vec<Spanned<Expr>> }`.
- `src/types.rs`:
  - `Type::Ghost(Box<Type>)` is **not** needed for general HM unification if ghostness is tracked as a boolean flag on bindings, parameters, and fields plus a `Ghost` wrapper only on `(ghost e)` expressions; keeping ghostness out of `Constraint::Prims(u16)` avoids any disruption to HM constraints.
  - `src/macro_expand.rs` adds `defspec`, `ghost`, and `let-ghost` to the hygiene walker (renaming `let-ghost` binders identically to `let`).

---

## 4. Non-Interference Checker (`src/verify/spec_check.rs`)

To prove that erasing ghost code never changes runtime behavior, `src/verify/spec_check.rs` maintains a `ghost_vars: HashSet<String>` environment alongside `ExprContext`:

1. **Ghost sources:** `let-ghost` binders, `^(ghost T)` function parameters, `match` pattern variables bound to `^(ghost T)` record/variant fields, and `(get r ghost_field)` expressions are classified as **ghost**.
2. **Prohibited flows into `ExprContext::Runtime`:**
   - Reading any variable in `ghost_vars` while in `ExprContext::Runtime` is a compile error (`"ghost value cannot be used in runtime expression"`).
   - Passing a ghost value to a non-ghost function parameter, runtime `if` condition, runtime `match` scrutinee, runtime constructor field, or runtime return position is forbidden.
   - A `(ghost e)` expression may appear in `Runtime` position **only** as (a) an argument corresponding to a `^(ghost T)` parameter/field, or (b) a discarded non-final statement inside a `do` / `let` / `defn` body sequence (where its erased value is `unit`).
3. **Allowed flows into `ExprContext::Spec`:**
   - Runtime variables **may** be read freely inside `ExprContext::Spec` (`defspec`, `ghost`, `let-ghost` RHS, `requires`, `ensures`, `invariant`). Flow is strictly one-way: `Runtime -> Spec` is allowed, `Spec/Ghost -> Runtime` is forbidden.
4. **First-class closures with ghost params:** A `defn` with `^(ghost T)` parameters cannot be passed directly as an unadapted first-class runtime function value `(fn [T_rt] R)` (callers must wrap it in an explicit runtime `(fn [...] ...)` supplying the ghost arguments).

---

## 5. Erasure Pass (`src/verify/erase.rs`)

`src/verify/erase.rs` runs immediately before `src/lower/` (after `src/verify/contracts.rs` when `--check-contracts` is enabled):

| Construct | Erased Form Sent to `src/lower/` |
| :--- | :--- |
| `TypedProgram.specs` (`defspec`) | Removed completely (`specs.clear()`) |
| `TypedDefn` / `TypedFn` `^(ghost T)` params | Removed from `params` and from the function's `Type::Func` signature |
| Direct call / constructor call ghost args | Dropped from `args` (guaranteed pure by RFC-13, so no side effects lost) |
| `TypedRecordDef` / `TypedVariantDef` `^(ghost T)` fields | Removed from struct/variant layout and from `match` pattern positional args |
| `(let-ghost [x e ...] body ...)` | Replaced directly by `body` (single expr unwrapped directly, preserving tail-call position; multiple exprs wrapped in `Do(body)`) |
| `(ghost e)` in statement position | Replaced by `TypedExprKind::NilLit` (`PrimType::Unit`), which `src/lower/` + `src/emit_wat/` elide to **zero Wasm instructions** |
| Empty `let-ghost` (`(let-ghost [] b)`) | Replaced directly by `b` |

Because `src/lower/` receives a completely standard `TypedProgram` with zero ghost nodes, zero `defspec`s, and zero `PrimType::SpecInt`, existing monomorphization, closure conversion, `unit` elision, and `return_call` emission work unchanged.

---

## 6. End-to-End Example

```clojure
(defspec sum-prefix [^ (array i64) xs ^i64 n] -> int
  (if (<= n 0)
    0
    (+ (sum-prefix xs (- n 1)) (i64->int (array-get xs (- n 1))))))

(defn ^total sum-loop [^ (array i64) xs ^i64 i ^i64 acc ^(ghost int) math-acc] -> i64
  (requires
    (<= 0 i)
    (<= i (array-len xs))
    (= math-acc (sum-prefix xs i)))
  (if (= i (array-len xs))
    acc
    (let-ghost [next-math (+ math-acc (i64->int (array-get xs i)))]
      (sum-loop xs (+ i 1) (+ acc (array-get xs i)) (ghost next-math)))))

(defn main []
  (let [xs (array 10 20 30)]
    (print-i64 (sum-loop xs 0 0 (ghost 0)))
    (println "")))
```

After erasure, `sum-loop` lowers to `(func $sum_loop (param $xs (ref $arr_0)) (param $i i64) (param $acc i64) (result i64) ...)` with a proper `return_call $sum_loop` and zero ghost locals or `sum-prefix` code in `.wat`.

---

## 7. Verification Strategy

1. **`defspec` & non-interference tests (`tests/verify_ghost.rs`):**
   - Polymorphic and recursive `defspec` definitions typecheck cleanly and may call `^pure` `defn`s.
   - Rejects calling a `defspec` from runtime code, calling `println` inside a `defspec`, or using a `let-ghost` variable / `^(ghost T)` parameter / ghost record field in a runtime `if`, `match`, return value, or function call.
   - Rejects passing a `defn` with `^(ghost T)` params directly as a runtime higher-order callback.
2. **Erasure & runtime tests (`tests/verify_ghost.rs` with `wasmtime`):**
   - Programs using `defspec`, `ghost`, `let-ghost`, `^(ghost T)` params, and `^(ghost T)` record/ADT fields compile to **byte-for-byte identical `.wat`** as the manually stripped runtime program.
   - Deep tail-recursive `sum-loop` (`n = 200_000`) wrapped in `let-ghost` preserves `return_call` and executes in `wasmtime` without stack overflow.
   - Empty `let-ghost` and `(ghost ...)` statements in `do` blocks emit zero extra WAT instructions (`unit` elision).
   - Macro hygiene test: a macro introducing `(let-ghost [g ...] ...)` does not capture caller bindings and round-trips via `wilo expand`.
