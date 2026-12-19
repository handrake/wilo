# RFC-15: Specification Logic Expressions (`==>`, `<=>`, `forall`, `exists`) and Mathematical Integers (`int`)

- **Status:** Implemented
- **Date:** 2026-12-19
- **Depends on:** RFC-12 (`docs/rfcs/rfc-12.md`), RFC-13 (`docs/rfcs/rfc-13.md`), RFC-14 (`docs/rfcs/rfc-14.md`)
- **Target:** Spec-only logical connectives and quantifiers (`==>`, `<=>`, `forall`, `exists`), unbounded mathematical integer type `int` (`PrimType::SpecInt`) with exact arithmetic and widening conversions, `src/verify/spec_check.rs` runtime-leak prevention, and `--check-contracts` handling

---

## 1. Summary

Executable boolean expressions over fixed-width `i32`/`i64` values are insufficient for expressive formal specifications. Expressing array sortedness requires universal quantification (`forall`), stating absence of signed overflow requires unbounded mathematical arithmetic (`(+ (i64->int a) (i64->int b)) <= 9223372036854775807`), and stating conditional postconditions cleanly requires implication (`==>`) and equivalence (`<=>`).

RFC-15 introduces Wilo's **specification logic sublanguage** and the spec-only mathematical integer type **`int`**:

1. **Logical connectives & quantifiers:** `(==> p q)`, `(<=> p q)`, `(forall [^T x ...] body)`, and `(exists [^T x ...] body)`.
2. **Mathematical integer type `int` (`PrimType::SpecInt`):** Arbitrary-precision signed integers (`ℤ`) existing exclusively in specification space, supporting exact `+`, `-`, `*`, `neg`, `abs`, `min`, `max`, `int-div`, `int-mod`, `=`, `!=`, `<`, `<=`, `>`, `>=`, and exact widening conversions `i32->int` and `i64->int`.
3. **Specification isolation (`src/verify/spec_check.rs`):** A dedicated post-HM pass enforcing that no spec-only expression or `int`-typed value can ever leak into runtime code.
4. **`--check-contracts` compatibility:** Executable connectives (`==>`, `<=>`) lower cleanly to runtime checks, while non-executable quantifiers and `int` expressions are cleanly handled with warnings (default) or hard errors (`--check-contracts=strict`).

### Goals (Milestone 15)
- Reuse Wilo's existing constrained Rank-1 HM machinery (`Constraint::Prims(u16)`) so arithmetic and comparison operators (`+`, `-`, `*`, `<`, `<=`, `=`, etc.) work uniformly on `int` without breaking runtime integer defaulting (`i64`).
- Match SMT-LIB2's exact `Int` theory (`div` and `mod` with Euclidean semantics) so Phase 2 encoding has zero semantic impedance mismatch.
- Guarantee `PrimType::SpecInt`, `Forall`, `Exists`, `Implies`, and `Iff` are completely erased before `src/lower/` and never reach WasmGC emission.

### Non-Goals (Deferred to Future RFCs)
- User-defined mathematical reals (`real`) or bitvector literal syntax (Phase 4).
- Quantifier trigger annotations (`:trigger`) and quantifier instantiation strategies (Phase 3).
- Bounded finite-domain quantifier execution in `--check-contracts` (e.g., running `(forall [^i64 i] (==> (and (<= 0 i) (< i n)) ...))` as a loop).
- Multi-arity `==>` chains beyond standard right-associative sugar (macros can provide `(==> a b c)` if desired).

---

## 2. Specification Logic Expressions

### 2.1 Surface Syntax

| Form | Typing Rule | Semantics |
| :--- | :--- | :--- |
| `(==> p q)` | `p : bool`, `q : bool` → `bool` | Logical implication (`¬p ∨ q`). Right-hand side `q` is checked for well-definedness (safety VCs) under the path assumption `p = true` (short-circuiting). |
| `(<=> p q)` | `p : bool`, `q : bool` → `bool` | Logical biconditional (`p ↔ q`). Both sides must be well-defined unconditionally. |
| `(forall [^T1 x1 ^T2 x2 ...] body)` | Each `xi : Ti`, `body : bool` → `bool` | Universal quantification over all inhabitants of `T1 × ... × Tk`. |
| `(exists [^T1 x1 ^T2 x2 ...] body)` | Each `xi : Ti`, `body : bool` → `bool` | Existential quantification over inhabitants of `T1 × ... × Tk`. |

- Quantifier binder vectors follow the exact same `^Type name` syntax as `fn`/`defn` parameters. Each binder **must** have an explicit type annotation (or be uniquely determined by HM unification without leaving unconstrained type variables; explicit `^T` is recommended and required for `int` quantifiers when unconstrained).
- Quantifiers may bind one or more variables in a single vector (left-to-right lexical scope, rejecting duplicate names in the same binder vector) and may be nested arbitrarily.

### 2.2 AST & Typed IR Extensions

```rust
// src/ast.rs — new Expr variants
Expr::Implies { lhs: Box<Spanned<Expr>>, rhs: Box<Spanned<Expr>> }
Expr::Iff { lhs: Box<Spanned<Expr>>, rhs: Box<Spanned<Expr>> }
Expr::Forall { binders: Vec<Param>, body: Box<Spanned<Expr>> }
Expr::Exists { binders: Vec<Param>, body: Box<Spanned<Expr>> }
```

- Matching variants are added to `TypedExprKind` in `src/typecheck/mod.rs`.
- `src/macro_expand.rs` recognizes `forall` and `exists` binder vectors for hygienic renaming (`maybe_rename_binder`), identical to `fn` parameter lists, so macros can safely construct quantified specifications.

---

## 3. Unbounded Mathematical Integers (`int`)

### 3.1 `PrimType::SpecInt` & HM Constraint Integration (`src/types.rs`)

Add `PrimType::SpecInt` (surface keyword `int`) to `src/ast.rs` and assign `BIT_SPEC_INT: u16 = 1 << 10` in `src/types.rs`:

```rust
const BIT_SPEC_INT: u16 = 1 << 10;

// Runtime integer/numeric masks are extended to allow `int` in spec contexts
// while preserving existing runtime defaulting:
const MASK_SPEC_INT: u16 = MASK_INT | BIT_SPEC_INT;      // i32 | i64 | int
const MASK_SPEC_NUM: u16 = MASK_NUM | BIT_SPEC_INT;      // i32 | i64 | f32 | f64 | int
const MASK_ORD: u16 = MASK_SPEC_NUM | BIT_CHAR | BIT_STR | BIT_BYTES;
const MASK_EQ: u16 = MASK_ORD | BIT_BOOL | BIT_UNIT;
```

- **Preserving runtime numeric defaulting:**
  - `Constraint::default_prim` continues to default `MASK_SPEC_INT` / `MASK_INT` / `MASK_SPEC_NUM` / `MASK_NUM` to `PrimType::I64` in runtime code, and `BIT_SPEC_INT` alone defaults to `PrimType::SpecInt`.
  - Integer literals (unannotated `42`) receive `Constraint::SPEC_INT`, so `(+ (i64->int x) 1)` infers `1 : int` automatically without requiring `(as int 1)`, while `(+ x 1)` where `x : i64` infers `1 : i64` identically to before.
  - `int` is **excluded** from `Constraint::HASH` and from bitwise built-ins (`bit-and`, `shl`, `popcnt`, etc., which remain restricted to fixed-width `MASK_INT = i32 | i64`).
  - `int` is **excluded** from runtime `/` and `%` (truncating machine division); exact Euclidean division uses dedicated spec built-ins `int-div` and `int-mod` below.

### 3.2 Mathematical Integer Built-ins (`src/typecheck/builtin.rs`)

| Built-in | Type | Effect | Semantics |
| :--- | :--- | :--- | :--- |
| `i32->int` | `(fn [i32] int)` | `PureTotal` | Exact value-preserving widening from signed 32-bit integer to `ℤ` |
| `i64->int` | `(fn [i64] int)` | `PureTotal` | Exact value-preserving widening from signed 64-bit integer to `ℤ` |
| `int-div` | `(fn [int int] int)` | `PurePartial` | Exact Euclidean quotient `q` matching SMT-LIB2 `div` (`b != 0`) |
| `int-mod` | `(fn [int int] int)` | `PurePartial` | Exact Euclidean remainder `r` matching SMT-LIB2 `mod`: `a = b * q + r` with `0 <= r < |b|` (`b != 0`) |

- Because `+`, `-`, `*`, `neg`, `abs`, `min`, `max` on `int` never overflow and never trap, they are strictly `PureTotal` in mathematical arithmetic.
- `int-div` and `int-mod` require `b != 0` as a well-definedness obligation (matching SMT-LIB2's uninterpreted behavior at `b = 0`).
- Integer literals larger than `i64::MAX` or smaller than `i64::MIN` (already stored as `i128` in `Expr::IntLit(i128, Option<IntWidth>)`) are valid as `int` literals in spec contexts while still rejected if defaulted to `i32`/`i64`.

---

## 4. Specification Context Checker (`src/verify/spec_check.rs`)

After `src/typecheck/` succeeds, `src/verify/spec_check.rs` walks the entire `TypedProgram` tracking `ExprContext`:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExprContext {
    Runtime,
    Spec,
}
```

Rules enforced unconditionally (in `Erased`, `CheckContracts`, and `Verify` modes):
1. **No spec-only expressions in `Runtime`:** `Implies`, `Iff`, `Forall`, `Exists`, `i32->int`, `i64->int`, `int-div`, and `int-mod` are rejected with a `"spec"` `CompileError` if encountered in `ExprContext::Runtime`.
2. **No `SpecInt` types in `Runtime`:** Every `TypedExpr.ty`, `TypedDefn` runtime parameter/return type, runtime `TypedRecordDef` field, and runtime `TypedAdtDef` variant field must contain zero occurrences of `PrimType::SpecInt` (recursively checking tuples, arrays, functions, and named type arguments).
3. **Context transitions:** `requires`, `ensures` (RFC-14), `defspec`, `ghost`, `let-ghost` bindings (RFC-16), and `invariant` (RFC-17) enter `ExprContext::Spec`.
4. **Effect gate:** Inside `ExprContext::Spec`, `src/verify/effects.rs` forbids `Effect::Effectful`.

### 4.1 Interaction with `--check-contracts` (RFC-14)

When `VerifyMode::CheckContracts { strict }` lowers contracts to runtime assertions:
- `(==> p q)` is **executable** and lowers to `(if p q true)` (preserving short-circuiting so `q` is not evaluated when `p` is `false`).
- `(<=> p q)` is **executable** and lowers to `(= p q)`.
- Clauses containing `forall`, `exists`, or any `PrimType::SpecInt` subexpression (`int`, `i32->int`, `i64->int`, `int-div`, `int-mod`) are **non-executable**:
  - Under `--check-contracts` (`strict = false`): the individual non-executable clause is skipped during runtime instrumentation and a structured warning is emitted to `stderr` with its file/line span; all remaining executable clauses on the same function are still checked at runtime.
  - Under `--check-contracts=strict` (`strict = true`): any non-executable clause is rejected as a compile error, guaranteeing that no contract assertion is silently omitted.

---

## 5. End-to-End Example

```clojure
(defn ^total checked-midpoint [^i64 lo ^i64 hi] -> i64
  (requires
    (<= 0 lo)
    (<= lo hi))
  (ensures [mid]
    (<= lo mid)
    (<= mid hi)
    ;; Overflow-free mathematical specification using `int` and `int-div`
    (= (i64->int mid) (int-div (+ (i64->int lo) (i64->int hi)) 2)))
  ;; Runtime implementation avoids i64 overflow via `lo + (hi - lo) / 2`
  (+ lo (/ (- hi lo) 2)))

(defn ^pure array-all-nonneg? [^ (array i64) xs] -> bool
  (ensures [ok]
    (<=> ok (forall [^i64 i]
              (==> (and (<= 0 i) (< i (array-len xs)))
                   (>= (array-get xs i) 0)))))
  (letrec [go (fn [^i64 i] -> bool
                (if (= i (array-len xs))
                  true
                  (if (< (array-get xs i) 0)
                    false
                    (go (+ i 1)))))]
    (go 0)))

(defn main []
  (print-i64 (checked-midpoint 100 200))
  (println ""))
```

---

## 6. Verification Strategy

1. **Typecheck & spec-isolation tests (`tests/verify_spec_logic.rs`):**
   - `==>`, `<=>`, `forall`, `exists` typecheck cleanly inside `requires`/`ensures` and reject non-`bool` operands or bodies.
   - `int` arithmetic (`+`, `-`, `*`, `abs`, `min`, `max`, `int-div`, `int-mod`), comparisons, and `i32->int`/`i64->int` widenings typecheck cleanly without altering `i64` defaulting in runtime functions.
   - Rejects `int` in runtime `defn` signatures, `let` bindings, `array`/`tuple` runtime values, and rejects `==>`, `forall`, `exists`, `i64->int` in runtime bodies.
   - Rejects `bit-and` and `hash` on `int`.
2. **`--check-contracts` tests (`tests/verify_spec_logic.rs` with `wasmtime`):**
   - `(==> (not (= d 0)) (= (/ n d) q))` short-circuits safely when `d == 0` under `--check-contracts` without triggering division-by-zero.
   - `(<=> a b)` executes accurately under `--check-contracts`.
   - Non-executable `forall` / `int` clauses emit a warning and skip cleanly under `--check-contracts`, and fail compilation under `--check-contracts=strict`.
3. **Erasure test:** `checked-midpoint` and `array-all-nonneg?` compile to byte-for-byte identical `.wat` in `Erased` mode as their unannotated counterparts.
