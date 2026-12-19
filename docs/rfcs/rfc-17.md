# RFC-17: Data Invariants on Records (`defrecord`) and Algebraic Data Types (`deftype`)

- **Status:** Implemented
- **Date:** 2026-12-19
- **Depends on:** RFC-2 (`docs/rfcs/rfc-2.md`), RFC-14 (`docs/rfcs/rfc-14.md`), RFC-15 (`docs/rfcs/rfc-15.md`), RFC-16 (`docs/rfcs/rfc-16.md`)
- **Target:** `(invariant ...)` clauses on `defrecord` and `deftype`, construction-site proof obligations, elimination-site assumptions, sound induction discipline for recursive types, and optional `--check-contracts` instrumentation

---

## 1. Summary

Wilo's standard library and data structures rely heavily on structural invariants: a `Vec` keeps `len == count(root)`, an `OrdMap` AVL `Node` maintains `|height(l) - height(r)| <= 1` and BST ordering, and a `HashMap` `HashBitmap` maintains `(array-len children) == (i32->i64-u (popcnt bitmap))`. Without first-class data invariants, every function taking such a type must repeat the same boilerplate in its `requires` and `ensures` clauses.

RFC-17 attaches **data invariants** directly to `defrecord` and `deftype` declarations:

1. **Surface syntax:** Optional `(invariant <spec-expr> ...)` clauses on `defrecord` (referencing fields directly by name) and on `deftype` (both per-variant invariants and whole-type `[self]` recursive invariants).
2. **Construction-site proof obligations:** Every constructor call (`(Record ...)` or `(Variant ...)`) must establish the type's invariant.
3. **Elimination-site assumptions:** Pattern matching (`match`), record field access (`get`), and function entry on parameters of an invariant-bearing type automatically assume the invariant holds.
4. **Soundness for recursive & generic types:** Prevents circular self-assumption during construction while allowing well-founded structural induction over strictly smaller sub-terms.
5. **Optional dynamic checking (`--check-contracts`):** Executable invariants can be checked automatically at every constructor site under `--check-contracts`, and erased completely in default builds.

### Goals (Milestone 17)
- Eliminate repetitive structural preconditions/postconditions across functions operating on records and ADTs.
- Support both flat field invariants on `defrecord`, per-variant payload invariants on `deftype`, and whole-type recursive invariants using `defspec` (RFC-16).
- Preserve Wilo's monomorphic WasmGC representation: invariants are purely logical (erased to zero extra struct fields or tags in `.wat`).

### Non-Goals (Deferred to Future RFCs)
- Refinement/subset type aliases outside nominal `defrecord`/`deftype` (e.g., `(deftype PosI64 {x : i64 | (> x 0)})`).
- Mutable/typestate invariants on `bytes-builder` (Phase 4).
- Automated inductive proof generation for recursive ADT invariants (Phase 3).

---

## 2. Surface Syntax & AST Representation

### 2.1 Record Invariants (`defrecord`)

One or more `(invariant <spec-expr>+)` clauses may follow the field vector of `defrecord`. All field names (both runtime and `^(ghost T)` fields from RFC-16) are directly in scope:

```clojure
(defrecord Slice [a]
  [^(array a) data
   ^i64 start
   ^i64 end]
  (invariant
    (<= 0 start)
    (<= start end)
    (<= end (array-len data))))
```

### 2.2 Algebraic Data Type Invariants (`deftype`)

`deftype` supports two complementary forms:

1. **Whole-type invariant (`(invariant [self] <spec-expr>+)`):** Placed after all variant declarations. Binds `self` to the constructed ADT value, typically calling a `defspec` predicate:
   ```clojure
   (deftype IntList
     (INil)
     (ICons i64 IntList)
     (invariant [self] (sorted-list? self)))
   ```
2. **Per-variant invariant:** A trailing `(invariant [p1 ... pk] <spec-expr>+)` clause inside a variant declaration, binding positional names for that variant's `k` fields:
   ```clojure
   (deftype Interval
     (Empty)
     (Closed i64 i64 (invariant [lo hi] (<= lo hi))))
   ```
   - Whole-type and per-variant invariants may both appear on the same `deftype`; their conditions are conjoined for any construction of that variant.
   - If a variant has a per-variant invariant, the number of binders in `[p1 ... pk]` must match the variant's arity `k` (checked in `src/parser.rs`).

### 2.3 AST & Typed IR Impact

```rust
// src/ast.rs
#[derive(Debug, Clone, PartialEq)]
pub struct InvariantClause {
    pub binders: Vec<(String, Span)>, // empty for defrecord (fields in scope); [self] or [p1..pk] for deftype
    pub exprs: Vec<Spanned<Expr>>,
    pub span: Span,
}
```

- Add `pub invariants: Vec<InvariantClause>` to `RecordDef` and `AdtDef`, and `pub invariant: Option<InvariantClause>` to `VariantDef` in `src/ast.rs` (mirrored on `TypedRecordDef`, `TypedAdtDef`, and `TypedVariantDef` in `src/typecheck/mod.rs`).
- `src/macro_expand.rs` walks `defrecord`/`deftype` invariant clauses with proper hygiene for `[self]` and `[p1 ... pk]` binders.

---

## 3. Typechecking, Obligations & Soundness Rules

### 3.1 Typechecking & Spec Context
- All invariant expressions are typechecked in `ExprContext::Spec` (RFC-15) and must unify with `PrimType::Bool`.
- Inside a generic `defrecord`/`deftype` parameterized by `[a b ...]`, invariant expressions may reference the type parameters `a`, `b`, ... and call polymorphic `defspec`s.
- **Constraint propagation:** If a record/ADT invariant uses a constrained operator (such as `<=` on type parameter `a`), the type parameter's constraint is recorded on the invariant and checked whenever the type is instantiated (or must be explicitly satisfied at every instantiation site; rejecting unresolvable constraints at `typecheck` time keeps monomorphization sound).
- Purity (`src/verify/effects.rs`) forbids any `Effectful` call inside an invariant.

### 3.2 Construction-Site Obligations vs. Elimination-Site Assumptions

Let `Inv_T(x)` denote the conjunction of all invariants attached to type `T` (including the matching variant's per-variant invariant if `T` is an ADT):

1. **Construction (Proof Obligation):**
   - Every expression `(R e1 ... en)` constructing a `Record` of type `T` generates a `VerifyReport` obligation of kind `ObligationKind::DataInvariant` requiring `Inv_T(R(e1, ..., en))` under the current path condition.
   - Every expression `(V e1 ... ek)` constructing variant `V` of ADT `T` generates `ObligationKind::DataInvariant` requiring both `Inv_V(e1, ..., ek)` and `Inv_T(V(e1, ..., ek))`.
2. **Elimination & Entry (Free Assumption):**
   - At `defn` entry, for every parameter `x : T`, `Inv_T(x)` is assumed automatically (including nested record/ADT types inside tuples and arrays, e.g., every element `xs[i]` of `^(array T)` satisfies `Inv_T(xs[i])`).
   - At `(get r field)` where `r : R`, `Inv_R(r)` is assumed.
   - Inside each `match` arm matching `(R x1 ... xn)` or `(V x1 ... xk)` on scrutinee `s : T`, both `Inv_T(s)` and `Inv_V(x1, ..., xk)` (plus `Inv_{Ti}(xi)` for each field type `Ti`) are assumed.
   - Because Wilo values are strictly immutable (except `bytes-builder`, which cannot contain user types), once an invariant is established at construction it holds for the entire lifetime of the value—no frame/mutation re-validation is ever needed.

### 3.3 Preventing Unsound Circular Self-Assumption in Recursive Types

Recursive ADTs (like `IntList` or AVL `Tree`) create a classic soundness hazard if a verifier naively assumes `Inv_T(self)` while proving `Inv_T(self)` at a constructor site. RFC-17 enforces two strict rules:

1. **Sub-term-only assumption at construction:** When checking the invariant obligation for `(ICons h t)`:
   - The verifier **may** assume `Inv_IntList(t)` (because `t` is an already-constructed, strictly smaller finite value—valid by well-founded structural induction over Wilo's acyclic WasmGC inductive types).
   - The verifier **must never** assume `Inv_IntList((ICons h t))` while proving the obligation for `(ICons h t)` itself.
2. **Well-founded invariant predicates:** Any recursive `defspec` referenced inside `Inv_T` must be structurally decreasing on its recursive `T` argument (enforced syntactically in Phase 1 for direct recursion on pattern-matched sub-terms, and generalized by Phase 3 termination checking), and must not use `Inv_T` itself axiomatically inside its own body. Non-structurally-decreasing invariant predicates are rejected to prevent circularity like `(defspec loop? [x] -> bool (loop? x))`.

---

## 4. Runtime Checking (`--check-contracts`) & Erasure

- **`VerifyMode::Erased` (default):** `src/verify/erase.rs` strips all `invariants` from `TypedRecordDef`, `TypedAdtDef`, and `TypedVariantDef` before `src/lower/`. Emitted `.wat` is byte-for-byte identical to the unannotated types.
- **`VerifyMode::CheckContracts { strict }`:**
  - For every constructor call `(R e1 ... en)` or `(V e1 ... ek)` whose type has invariants, `src/verify/contracts.rs` wraps the construction in a `let` binding evaluating each argument **once**, checks every executable invariant via `(assert ...)`, and returns the constructed value:
    ```clojure
    ;; Conceptual instrumentation of (Closed a b)
    (let [__p0 a __p1 b]
      (assert (<= __p0 __p1))
      (Closed __p0 __p1))
    ```
  - For whole-type `(invariant [self] e)`, `__self` is bound to the constructed value, `(assert e)` runs, and `__self` is returned.
  - Non-executable invariants (`forall`, `exists`, `int`, or calls to non-executable `defspec`s) follow the exact RFC-15 `--check-contracts` policy (warn & skip by default; compile error under `--check-contracts=strict`).
  - Note: checking a recursive whole-type invariant at every constructor call takes `O(size)` per construction under `--check-contracts`; per-variant local invariants (e.g., `(<= lo hi)` or AVL balance `|hl - hr| <= 1`) remain `O(1)`.

---

## 5. End-to-End Example

```clojure
(defrecord Slice [a]
  [^(array a) data
   ^i64 start
   ^i64 end]
  (invariant
    (<= 0 start)
    (<= start end)
    (<= end (array-len data))))

(defn ^total slice-len [s] -> i64
  (ensures [n] (>= n 0))
  (match s
    [(Slice _ lo hi) (- hi lo)])) ;; `lo <= hi` assumed automatically from Slice invariant

(defn ^total slice-get [s ^i64 i]
  (requires (<= 0 i) (< i (slice-len s)))
  (match s
    [(Slice data lo _)
     ;; Safe without repeating `0 <= lo <= hi <= (array-len data)`!
     (array-get data (+ lo i))]))

(defn main []
  (let [s (Slice (array 10 20 30 40) 1 3)]
    (print-i64 (slice-get s 1))
    (println "")))
```

---

## 6. Verification Strategy

1. **Parser, hygiene & typecheck tests (`tests/verify_invariants.rs`):**
   - `defrecord` invariants referencing both runtime and `^(ghost T)` fields, generic `Slice [a]`, `deftype` per-variant invariants, and whole-type `[self]` invariants.
   - Rejects non-`bool` invariant expressions, arity mismatch in per-variant `[p1 ... pk]` binders, `Effectful` calls in invariants, and non-structurally-decreasing self-recursive invariant `defspec`s.
   - Macro hygiene test for `defrecord`/`deftype` generated by `defmacro`.
2. **Runtime `--check-contracts` tests (`tests/verify_invariants.rs` with `wasmtime`):**
   - Valid `(Slice xs 1 3)` and `(Closed 2 5)` succeed and evaluate constructor arguments exactly once.
   - Invalid `(Slice xs 3 1)` and `(Closed 5 2)` trap immediately at construction time under `--check-contracts`.
   - Non-executable quantified invariant warns/skips under `--check-contracts` and fails compilation under `--check-contracts=strict`.
3. **Erasure test:** Annotated `defrecord` and `deftype` compile to byte-for-byte identical `.wat` in `Erased` mode.
