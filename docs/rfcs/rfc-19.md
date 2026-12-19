# RFC-19: Verification Core IR (`VerifyIR`) and Weakest-Precondition VC Generator (`src/verify/vcgen.rs`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-14 (`docs/rfcs/rfc-14.md`), RFC-15 (`docs/rfcs/rfc-15.md`), RFC-16 (`docs/rfcs/rfc-16.md`), RFC-17 (`docs/rfcs/rfc-17.md`), RFC-18 (`docs/rfcs/rfc-18.md`)
- **Target:** ANF-style `VerifyIR` (`src/verify/ir.rs`) lowered from `TypedProgram` and a linear-size weakest-precondition (`wp`) verification condition generator (`src/verify/vcgen.rs`)

---

## 1. Summary

Wilo's runtime compiler pipeline (`src/typecheck/` → `src/lower/` → `src/emit_wat/`) erases contracts, ghost bindings, and specification-only types (`src/verify/erase.rs`) before monomorphization and WAT emission. Formal verification runs on a parallel branch directly off `TypedProgram`, keeping `src/lower/` and `src/emit_wat/` untouched.

Generating SMT verification conditions (VCs) directly from nested `TypedExpr` trees causes two classic problems:
1. **Side-effect & subexpression duplication:** Re-evaluating nested calls, `let` blocks, or match scrutinees inside multiple safety checks duplicates work and breaks local naming.
2. **Exponential VC blowup:** Naive textbook weakest-precondition rules duplicate the postcondition `Q` along both branches of every `if` and every arm of a `match`:
   `wp(if c then e1 else e2, Q) = (c ==> wp(e1, Q)) && (!c ==> wp(e2, Q))`
   With `n` sequential branches, naive `wp` produces formulas of size `O(2^n)`, choking SMT solvers on ordinary Wilo functions.

RFC-19 introduces two foundational verification modules:
1. **`src/verify/ir.rs` (`VerifyIR`):** An immutable, A-Normal Form (ANF) verification IR lowered from `TypedProgram` that preserves source spans, `^pure`/`^total` annotations, `requires`/`ensures` contracts, `defspec` bodies, `ghost`/`let-ghost` bindings, type invariants, exhaustive `match` decision trees, and explicit safety check nodes.
2. **`src/verify/vcgen.rs`:** A modular weakest-precondition (`wp`) VC generator using **let-shared continuation naming** (Flanagan-Saxe style DAG sharing) that emits compact, linear-size `VcObligation` values tagged with precise `VcKind` and `Span` metadata.

### Goals
- Keep `VerifyIR` lightweight, `std`-only, and strictly separated from WasmGC lowering (`src/lower/`).
- Preserve Wilo's left-to-right strict evaluation order during ANF lowering so safety obligations fire in the exact order they would trap in `wasmtime`.
- Guarantee `O(|CFG|)` VC size across nested `if`/`match` expressions via shared boolean/value `Let` bindings in the formula DAG.
- Implement sound modular call verification: assert callee `requires`, bind fresh return symbol, assume callee `ensures` and result type invariants.
- Decompose verification into independent per-obligation `VcObligation` units so downstream SMT solving (RFC-20), caching (RFC-26), and counterexample reporting (RFC-24) pinpoint individual failures cleanly.

### Non-Goals
- SMT-LIB2 text emission or external solver invocation (RFC-20).
- Concrete theory encodings for bitvectors, floats, ADTs, or arrays (RFC-21 through RFC-23).
- Bounded recursive unrolling (`--bmc`, RFC-25) or polymorphic sort abstraction (RFC-27).
- Higher-order closure specification inference beyond explicit function contracts.

---

## 2. `VerifyIR` Design (`src/verify/ir.rs`)

### 2.1 Core Representation

Every intermediate value in `VerifyIR` is bound to a unique `VarId(u32)` in Static Single Assignment (SSA) / ANF form, eliminating variable shadowing before VC generation:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VarId(pub u32);

#[derive(Debug, Clone)]
pub struct VerifyProgram {
    pub records: Vec<VerifyRecord>,      // with RFC-17 invariants
    pub adts: Vec<VerifyAdt>,            // grouped with SCC info
    pub specs: Vec<VerifySpec>,          // `defspec` pure logical functions
    pub defns: Vec<VerifyDefn>,          // executable functions to verify
}

#[derive(Debug, Clone)]
pub struct VerifyDefn {
    pub name: String,
    pub is_pure: bool,
    pub is_total: bool,
    pub type_params: Vec<(TypeVarId, Constraint)>,
    pub params: Vec<(VarId, String, Type)>,
    pub ret_ty: Type,
    pub requires: Vec<(Formula, Span)>,
    pub ensures: Vec<(VarId, Formula, Span)>, // VarId binds `[res]`
    pub body: VExpr,
    pub span: Span,
}
```

### 2.2 ANF Expressions & Explicit Safety Nodes

Complex expressions are normalized into `VAtom` (constants, local `VarId`, constructors over atoms) and `VExpr` (binding forms, branches, calls, and checks):

```rust
#[derive(Debug, Clone)]
pub enum VExpr {
    Atom(VAtom, Type, Span),
    Let {
        var: VarId,
        name: String,
        is_ghost: bool,
        rhs: Box<VExpr>,
        body: Box<VExpr>,
        span: Span,
    },
    If {
        cond: VAtom,
        then_br: Box<VExpr>,
        else_br: Box<VExpr>,
        ty: Type,
        span: Span,
    },
    Match {
        scrutinee: VAtom,
        arms: Vec<VMatchArm>,
        ty: Type,
        span: Span,
    },
    Call {
        callee: VCallee, // Defn(name, type_args) | Spec(name, type_args) | Builtin(Builtin) | Closure(VarId)
        args: Vec<VAtom>,
        ty: Type,
        span: Span,
    },
    /// Explicit proof obligation inserted during lowering (does not alter value).
    Check {
        kind: VcKind,
        cond: Formula,
        message: String,
        span: Span,
        rest: Box<VExpr>,
    },
    /// Logical assumption (e.g., match guard, callee postcondition, ghost fact).
    Assume {
        cond: Formula,
        rest: Box<VExpr>,
    },
}
```

### 2.3 Automatic Safety Obligation Insertion

During `TypedProgram` → `VerifyIR` lowering, every trapping Wilo built-in (RFC-18) is preceded by a `VExpr::Check` carrying the exact source span of the operation:

| Wilo Operation | Inserted `VcKind` | Guard Condition (`Formula`) |
| :--- | :--- | :--- |
| `(/ a b)`, `(rem a b)` | `DivByZero` | `b != 0` |
| `(/ a b)`, `(rem a b)` on `i32`/`i64` | `IntOverflow` | `!(a == MIN && b == -1)` (and arithmetic overflow checks if enabled) |
| `(array-get a i)`, `(array-set a i v)`, `(array-remove a i)` | `ArrayBounds` | `0 <= i && i < array-len(a)` |
| `(array-insert a i v)` | `ArrayBounds` | `0 <= i && i <= array-len(a) && array-len(a) < 2147483647` |
| `(array-slice a s e)`, `(bytes-slice b s e)` | `ArrayBounds` | `0 <= s && s <= e && e <= len` |
| `(str-slice s start end)` | `Utf8Boundary` | `0 <= start && start <= end && end <= str-len(s) && is-utf8-boundary(s, start) && is-utf8-boundary(s, end)` |
| `(bytes-to-str b)` | `Utf8Boundary` | `bytes-valid-utf8?(b)` |
| `(assert p)` | `Assert` | `p == true` |
| `(RecordCtor f1 ... fn)` / `(VariantCtor ...)` | `Invariant` | Type invariant predicate on constructed value (RFC-17) |

Ghost bindings (`let-ghost`) and `ghost` assertions are retained in `VerifyIR` with `is_ghost: true` so they participate in proofs while `src/verify/erase.rs` strips them from WasmGC codegen.

---

## 3. Verification Conditions & Linear-Size `wp` (`src/verify/vcgen.rs`)

### 3.1 `VcKind` and `VcObligation`

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VcKind {
    Precondition,
    Postcondition,
    DivByZero,
    IntOverflow,
    ArrayBounds,
    Utf8Boundary,
    Unreachable,
    Assert,
    Invariant,
}

#[derive(Debug, Clone)]
pub struct VcObligation {
    pub id: String,               // e.g. "binary-search#3:ArrayBounds"
    pub fn_name: String,
    pub kind: VcKind,
    pub span: Span,
    pub related_span: Option<Span>, // e.g. callee `requires` or type `invariant` span
    pub message: String,
    pub params: Vec<(VarId, String, Type)>,
    pub assumptions: Vec<Formula>,  // caller `requires` + parameter type invariants
    pub formula: Formula,           // DAG-shared logical formula to prove valid
}
```

### 3.2 Avoiding Exponential Blowup via Shared Continuations

A `Formula` node includes `Formula::Let { var: VarId, val: Box<Term>, body: Box<Formula> }` and `Formula::LetBool { pred: VarId, val: Box<Formula>, body: Box<Formula> }`.

For any expression `e` returning value `r` followed by a continuation `Q(r)` (which may itself contain postconditions or subsequent `let` body obligations), `wp(e, Q)` binds the continuation once when `e` branches:

```text
wp(If(c, e1, e2), Q) =
  ;; When Q is non-trivial, hoist Q into a single shared continuation or
  ;; bind the branch result `r_join` once:
  let r_join = fresh_var() in
  let q_ok   = Q(r_join) in
    (c       ==> wp(e1, \v. (r_join = v) ==> q_ok))
    &&
    ((not c) ==> wp(e2, \v. (r_join = v) ==> q_ok))
```

In SMT-LIB2, `let` bindings over `Bool` (`q_ok`) and result values (`r_join`) are represented as shared DAG nodes inside Z3 and cvc5. Even 20 sequential `if`/`match` expressions produce a VC whose AST size is strictly `O(|e|)` instead of `O(2^20)`.

### 3.3 Modular Call Rule

When `wp` encounters `Call { callee: Defn(g), args, ty, span }` with continuation `Q`:

1. **Assert callee preconditions:** For each `(req_i, req_span)` in `g.requires` (substituted with `args`), emit a `Check(Precondition, req_i[params := args], span, related_span = Some(req_span))`.
2. **Havoc/bind return symbol:** Allocate a fresh `VarId` `res` of type `ty`.
3. **Assume callee postconditions & invariants:**
   - Substitute `args` and `res` into every `ens_j` in `g.ensures`.
   - If `ty` has an RFC-17 type invariant `Inv_T`, assume `Inv_T(res)`.
   - If `g` is `^pure` (RFC-15), additionally assert the functional congruence axiom `res = uf_g(args)` so two calls `(g x)` and `(g x)` with equal arguments are known to return equal results.
4. **Continue:** Return `Pre_g(args) && (forall_fresh res. (Ens_g(args, res) && Inv_T(res)) ==> Q(res))`.

For an impure call without `^pure`, no functional congruence axiom is added (two calls with the same arguments may observe different external WASI state or return distinct values), preserving soundness.

### 3.4 Obligation Splitting Mode

By default, `vcgen` splits a function's proof into **one `VcObligation` per check site plus one per `ensures` clause** (filtering unrelated post-checks out of earlier obligations via path-condition slicing):
- If a function has both an `ArrayBounds` bug on line 12 and a broken `Postcondition` on line 18, Wilo reports **both** with distinct counterexamples rather than masking the second behind the first.
- All obligations share the function's entry assumptions (parameters' `requires` + RFC-17 parameter invariants) and branch path guards leading to the obligation site.

---

## 4. End-to-End Example

Consider a pure array lookup helper:

```clojure
(defn ^pure safe-head-sum [^{array i64} xs ^i64 d] -> i64
  (requires (> (array-len xs) 0)
            (!= d 0)
            (not (and (= (array-get xs 0) -9223372036854775808) (= d -1))))
  (ensures [res] (= res (/ (array-get xs 0) d)))
  (let [h (array-get xs 0)]
    (/ h d)))
```

`VerifyIR` lowers the body into:
1. `Check(ArrayBounds, 0 <= 0 && 0 < array-len(xs), span_of_array_get)`
2. `Let v1 = Call(Builtin::ArrayGet, [xs, 0])`
3. `Check(DivByZero, d != 0, span_of_div)`
4. `Check(IntOverflow, !(v1 == I64_MIN && d == -1), span_of_div)`
5. `Let v2 = Call(Builtin::Div, [v1, d])`
6. `Atom(v2)`

`vcgen::generate_vcs` emits 4 independent `VcObligation`s (`ArrayBounds`, `DivByZero`, `IntOverflow`, `Postcondition`), each conditioned on the three `requires` clauses. All 4 discharge immediately in `unsat`.

---

## 5. Compiler Module Impacts

- `src/verify/ir.rs`: Defines `VerifyProgram`, `VerifyDefn`, `VExpr`, `VAtom`, `VMatchArm`, `Formula`, `Term`, and `lower_typed_program(&TypedProgram) -> VerifyProgram`.
- `src/verify/vcgen.rs`: Defines `VcKind`, `VcObligation`, DAG-shared `wp`, modular call rule, and `generate_vcs(&VerifyProgram) -> Vec<VcObligation>`.
- `src/verify/mod.rs`: Orchestrates `spec_check` → `effects` → `ir::lower_typed_program` → `vcgen::generate_vcs`.

---

## 6. Verification Strategy

1. **ANF lowering unit tests (`src/verify/ir.rs`):**
   - Verifies strict left-to-right binding order for nested calls (`(f (g x) (h y))`), short-circuiting `and`/`or` lowered to `If`, exhaustive `match` arms, and ghost binding preservation.
   - Verifies every trapping built-in emits the expected `VExpr::Check` with exact `Span`.
2. **Linear-size VC stress test (`src/verify/vcgen.rs`):**
   - Generates a synthetic function with 25 sequential `if` expressions; asserts generated `Formula` node count is linear (`< 2000` nodes, not `2^25`).
3. **Modular call soundness tests:**
   - Calling a function with unsatisfied `requires` produces a failing `Precondition` VC; calling a `^pure` function twice proves `(= (f x) (f x))`; calling a non-`^pure` function twice does not.
4. **Zero-regression codegen check:** Confirms `wilo build` and `cargo test` produce identical WAT when `src/verify/` is added.
