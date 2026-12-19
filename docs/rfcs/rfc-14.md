# RFC-14: Function Contracts (`requires`, `ensures`) and Runtime Contract Checking (`--check-contracts`)

- **Status:** Implemented
- **Date:** 2026-12-19
- **Depends on:** RFC-12 (`docs/rfcs/rfc-12.md`), RFC-13 (`docs/rfcs/rfc-13.md`)
- **Target:** `requires`/`ensures` contract clauses on `defn`/`letrec`, HM typechecking and macro-hygiene integration, default zero-overhead erasure, and `--check-contracts` runtime assertion instrumentation

---

## 1. Summary

Function contracts—preconditions (`requires`) and postconditions (`ensures`)—are the primary interface between callers and callees in modular formal verification. Even before an SMT backend is attached, executable contracts act as machine-checked documentation and immediately enable dynamic contract testing during development and CI.

RFC-14 adds:
1. **Surface syntax:** Optional `(requires <expr> ...)` and `(ensures [<ret>] <expr> ...)` clauses inside `defn` (and `letrec` function bindings), placed after the parameter vector and optional `-> RetType`, before the body expressions.
2. **Typechecking & purity:** Every contract expression is typechecked as `bool` by Hindley-Milner (`src/typecheck/infer.rs`) and checked as pure (`Effect <= PurePartial`) by `src/verify/effects.rs`.
3. **Zero-overhead erasure (default):** `wilo build` and `wilo run` erase all contract clauses before `src/lower/`, yielding byte-for-byte identical `.wat`.
4. **Runtime contract checking (`--check-contracts`):** `wilo build --check-contracts` and `wilo run --check-contracts` lower executable `requires`/`ensures` into runtime assertions that trap cleanly on contract violation while evaluating arguments and return values exactly once.

### Goals (Milestone 14)
- Clean, unambiguous Clojure-style S-expression contract syntax that integrates seamlessly with `defmacro` hygiene and `wilo expand`.
- Full support for polymorphic `defn` contracts (including constrained numeric/orderable parameters).
- Single-evaluation semantics under `--check-contracts` (never re-evaluating side-effecting expressions or return values).
- Preserve WasmGC tail calls (`return_call` / `return_call_ref`) in `Erased` mode unconditionally, and in `--check-contracts` mode whenever a function has no `ensures` clauses.

### Non-Goals (Deferred to Future RFCs)
- Spec-only logical connectives (`==>`, `<=>`, `forall`, `exists`) and unbounded `int` (RFC-15).
- `defspec` and ghost code (RFC-16).
- `defrecord`/`deftype` data invariants (RFC-17).
- Blame tracking / higher-order contract wrappers on closure values (Phase 4).
- Custom contract failure messages printed before trapping (Phase 5 diagnostic polish; RFC-14 uses Wilo's `assert` trap semantics).

---

## 2. Surface Syntax & Grammar

Contract clauses appear in `defn` after the parameter vector and optional `-> RetType`, immediately preceding the body expressions:

```clojure
(defn binary-search [^ (array i64) xs ^i64 target ^i64 lo ^i64 hi] -> i64
  (requires
    (<= 0 lo)
    (<= lo hi)
    (<= hi (array-len xs)))
  (ensures [idx]
    (<= -1 idx)
    (< idx (array-len xs)))
  ;; body expressions follow
  ...)
```

### 2.1 Grammar Rules
- `requires-clause ::= (requires expr+)` — one or more boolean expressions.
- `ensures-clause ::= (ensures [ident] expr+) | (ensures expr+)` — optional single-element binder vector `[ret]` naming the return value, followed by one or more boolean expressions.
  - Because `[...]` cannot be a function call in Wilo S-expressions (`Expr` never starts with a bracket vector), `(ensures [r] ...)` vs `(ensures ...)` is parsed with 1-token lookahead and zero ambiguity.
- Multiple `requires` and `ensures` clauses are permitted before the body (e.g., grouping preconditions by topic); clauses of each kind are conjoined in source order.
- A `defn` must still have at least one body expression after all contract clauses (a function containing only `requires`/`ensures` and no body is a parse error).
- `letrec` bindings accept the same optional `requires`/`ensures` clauses inside their `(fn [params] (-> RetType)? (requires ...)* (ensures ...)* body+)` form.
- `requires` and `ensures` are recognized contextually as clause heads only in leading `defn`/`letrec` contract position; they are **not** valid in general expression position (calling `(requires true)` inside a body is rejected with a clear diagnostic rather than silently parsed as a contract).

### 2.2 AST & Typed IR Impact

```rust
// src/ast.rs
#[derive(Debug, Clone, PartialEq)]
pub struct EnsuresClause {
    pub ret_binder: Option<(String, Span)>,
    pub exprs: Vec<Spanned<Expr>>,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Contract {
    pub requires: Vec<Spanned<Expr>>,
    pub ensures: Vec<EnsuresClause>,
}
```

- Add `pub contract: Contract` to `Defn` and `LetRecBinding` in `src/ast.rs` (defaulting to empty `Vec`s).
- Add `TypedContract` (`requires: Vec<TypedExpr>`, `ensures: Vec<TypedEnsuresClause>`) to `TypedDefn` and `TypedLetRecBinding` in `src/typecheck/mod.rs`.

---

## 3. Macro Hygiene & Typechecking

### 3.1 Macro Expansion (`src/macro_expand.rs`)
- Update `defn` and `letrec` hygiene walkers in `src/macro_expand.rs` to scan leading `(requires ...)` and `(ensures ...)` clauses after the parameter vector and optional `-> RetType`:
  - Inside `requires`, parameter hygiene bindings are in scope.
  - Inside `ensures`, if `[ret]` is present, `ret` is renamed via `maybe_rename_binder` and added to the lexical scope for that `ensures` clause's expressions only (never leaking into sibling `ensures` clauses or the function body).
- Macros may expand into complete `defn` forms with contracts, or expand inside a `requires`/`ensures` expression (e.g., `(and a b)`, `(or a b)`).

### 3.2 Hindley-Milner Typechecking (`src/typecheck/infer.rs`)
- Contracts are typechecked inside the same SCC inference pass as the function body, with the function's parameter types `param_tys` and return type `ret_ty` in scope:
  1. For each `req` in `contract.requires`: infer `req` in `param_env` and unify its type with `Type::Prim(PrimType::Bool)`.
  2. For each `ens` in `contract.ensures`: extend `param_env` with `ret_binder -> ret_ty` (if named) and unify every expression in `ens.exprs` with `Type::Prim(PrimType::Bool)`.
  3. Typecheck the function body as usual and unify with `ret_ty`.
- **Polymorphic contracts:** Because contracts unify against the same fresh type variables as `params` and `ret_ty`, a contract using `<=` on parameter `x` adds `Constraint::ORD` to `x`'s type variable. When polymorphic contracts are checked under `--check-contracts`, `src/lower/monomorphize.rs` monomorphizes them naturally alongside the body with zero special cases.
- **Shadowing rule:** If an `ensures` binder `[ret]` has the same name as a parameter, it shadows the parameter inside that `ensures` clause (matching `let` scoping); a lint warning may be emitted if shadowing occurs.
- **Purity check (`src/verify/effects.rs`):** Every expression in `requires` and `ensures` must satisfy `eff <= Effect::PurePartial`; calling `println`, `clock-ns`, `bytes-builder-*`, or `fs--*` inside a contract is a compile error.

---

## 4. Runtime Contract Checking (`--check-contracts`)

### 4.1 Lowering Transformation (`src/verify/contracts.rs`)

When `VerifyMode::CheckContracts { strict }` is active, `src/verify/contracts.rs` rewrites each `TypedDefn` (and `TypedLetRecBinding`) **before** `src/verify/erase.rs` runs:

1. **Preconditions (`requires`):** Prepend `(assert req_i)` in source order to the front of the function body (parameter values are already bound to Wasm locals, so arguments are evaluated once by the caller).
2. **Postconditions (`ensures`):** If `contract.ensures` is non-empty, wrap the original body `B` in a synthetic `let` binding using a compiler-generated fresh local name `__wilo_contract_ret`:
   ```clojure
   ;; Conceptual desugaring of a body B with requires R1..Rm and ensures [r] E1..Ek:
   (do
     (assert R1)
     ...
     (assert Rm)
     (let [__wilo_contract_ret (do B)]
       (let [r __wilo_contract_ret]
         (assert E1)
         ...
         (assert Ek))
       __wilo_contract_ret))
   ```
   - When `ret_ty == PrimType::Unit`, `__wilo_contract_ret` has type `unit` (elided by `src/lower/` after evaluating `B` once), and `ensures` clauses still execute before returning `nil`.
   - Each `ensures` clause binds its own optional `[ret]` name to `__wilo_contract_ret`, preventing cross-clause binder leakage.
   - `contract.requires` and `contract.ensures` are then cleared so `src/lower/` sees plain typed expressions.

### 4.2 Tail-Call Preservation Semantics

| Mode | `requires` only | `ensures` present |
| :--- | :--- | :--- |
| **`Erased` (default)** | Proper tail calls preserved (`return_call` / `return_call_ref`) | Proper tail calls preserved (`return_call` / `return_call_ref`) |
| **`--check-contracts`** | Proper tail calls preserved (`requires` executes before body; body remains in tail position) | Body result must be checked after evaluation, so tail calls inside `B` become non-tail `call` / `call_ref` |

This distinction is explicit and deterministic: under `--check-contracts`, recursive functions with `ensures` use stack space proportional to recursion depth, whereas `requires`-only recursive functions remain `O(1)` stack. Under default `wilo build` / `wilo run`, tail calls are always preserved.

---

## 5. End-to-End Example

```clojure
(defn ^total safe-sub-nonneg [^i64 a ^i64 b] -> i64
  (requires (>= a b) (>= b 0))
  (ensures [res]
    (>= res 0)
    (= (+ res b) a))
  (- a b))

(defn main []
  (print-i64 (safe-sub-nonneg 10 3))
  (println ""))
```

- `wilo run example.wilo` prints `7` with zero contract checks in the emitted `.wat`.
- `wilo run --check-contracts example.wilo` verifies `10 >= 3`, `3 >= 0`, computes `7`, checks `7 >= 0` and `7 + 3 == 10`, and prints `7`.
- Calling `(safe-sub-nonneg 2 5)` traps immediately at runtime under `wilo run --check-contracts`.

---

## 6. Verification Strategy

1. **Parser, macro, & typecheck tests (`tests/verify_contracts.rs`):**
   - Multiple `requires`/`ensures` clauses, `ensures` with and without `[ret]` binder, polymorphic contracts (e.g. `(defn max2 [a b] (ensures [r] (>= r a) (>= r b)) ...)`), and `unit`-returning contracts.
   - Rejects non-`bool` contract expressions, missing body after contracts, `Effectful` calls inside contracts, and `(requires ...)` used inside normal expressions.
   - Macro hygiene test: a macro generating a `defn` with `(ensures [r] ...)` does not capture a caller variable named `r`, and `wilo expand` round-trips cleanly.
2. **Runtime `--check-contracts` tests (`tests/verify_contracts.rs` with `wasmtime`):**
   - Valid calls pass and return exact results; violated `requires` traps before executing an effectful body (proving precondition executes first); violated `ensures` traps after body execution.
   - Side-effect count test proving body expressions with `ensures` are evaluated **exactly once**.
   - Deep tail-recursive function (`n = 200_000`) with `requires` only succeeds under `--check-contracts` without stack overflow; same function with `ensures` succeeds in `Erased` mode without stack overflow.
3. **Erasure test:** Byte-for-byte identical `.wat` output in `Erased` mode compared to contract-free source.
