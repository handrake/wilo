# RFC-22: SMT Encoding of Algebraic Data Types, Records, Tuples, and Exhaustive Pattern Matching

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-2 (`docs/rfcs/rfc-2.md`), RFC-17 (`docs/rfcs/rfc-17.md`), RFC-20 (`docs/rfcs/rfc-20.md`)
- **Target:** SMT-LIB 2.6 `declare-datatypes` encoding (`src/verify/smt/datatypes.rs`) for `tuple`, `defrecord`, `deftype`, `get`, exhaustive `match`, and RFC-17 type invariants

---

## 1. Summary

Wilo programs rely heavily on immutable compound data types introduced in RFC-2: anonymous `tuple`s, named product types (`defrecord`), recursive and mutually recursive sum types (`deftype`), field projections (`get`), and exhaustive nested `match` expressions. RFC-17 further attaches structural `invariant` clauses to `defrecord` and `deftype` definitions (such as AVL balance invariants in `std/ordmap.wilo` or HAMT bitmap invariants in `std/hashmap.wilo`).

SMT-LIB 2.6 provides first-class algebraic datatypes via `declare-datatypes`, natively supported by both `z3` and `cvc5` with built-in injectivity, disjointness, and acyclicity axioms.

RFC-22 defines `src/verify/smt/datatypes.rs`, which translates Wilo's compound types, projections, pattern matching, and type invariants into clean, dependency-ordered SMT-LIB2 declarations and terms.

### Goals
- Encode `tuple`, `defrecord`, and `deftype` (including mutually recursive ADT cycles) into valid SMT-LIB 2.6 `declare-datatypes` grouped by strongly connected components (SCCs).
- Emit only the datatypes actually referenced by a `VcObligation` (keeping SMT scripts compact).
- Translate `(get target field)` and arbitrarily nested exhaustive `match` trees (literals, variables, wildcards, tuples, records, ADT variants) into crisp `ite` / tester / selector expressions.
- Encode RFC-17 type invariants soundly without causing quantifier instantiation loops (matching loops) in SMT solvers.

### Non-Goals
- Subtyping hierarchies (Wilo ADTs and records are flat sum-of-products without inheritance).
- Cyclic heap graphs (Wilo is purely immutable with no cyclic mutation, matching SMT algebraic datatype acyclicity).
- Arrays, `str`, and `bytes` sequence theories (RFC-23).

---

## 2. Datatype SCC Grouping and Emission (`src/verify/smt/datatypes.rs`)

### 2.1 Dependency Graph & SCC Ordering

SMT-LIB 2.6 requires every datatype referenced in a field to be declared either earlier or in the **same** `declare-datatypes` block (for mutually recursive types). `datatypes.rs` reuses Wilo's Tarjan SCC algorithm (`src/typecheck/scc.rs`) over the monomorphized/parametric type dependency graph of a `VcObligation`:
- Non-recursive types (`tuple`, `defrecord`, `Option`) are emitted in topological order.
- Mutually recursive ADTs (e.g., `Expr` ↔ `Stmt`) are emitted together in a single `declare-datatypes` group.
- Generic datatypes instantiated at concrete types (e.g., `(Option i64)`, `(Pair i64 str)`) receive canonical mangled sort names (`WiloADT_Option_i64`), while parametric VCs (RFC-27) emit either monomorphic instances over uninterpreted type-parameter sorts (`WiloADT_Option_a`) or SMT-LIB 2.6 parametric `par` sorts.

### 2.2 Tuples, Records, and ADTs

1. **Tuples `(tuple T0 T1 ... Tk)`:**
   ```smt2
   (declare-datatypes ((WiloTuple_i64_bool 0))
     (((wilo_mk_tuple_i64_bool
         (wilo_tup_0 Int)
         (wilo_tup_1 Bool)))))
   ```
   `(get t 0)` translates directly to `(wilo_tup_0 t)`.

2. **Records (`defrecord Point [^i64 x ^i64 y]`):**
   ```smt2
   (declare-datatypes ((WiloRec_Point 0))
     (((wilo_mk_Point
         (wilo_fld_Point_x Int)
         (wilo_fld_Point_y Int)))))
   ```
   `(Point 3 4)` emits `(wilo_mk_Point 3 4)`; `(get p x)` emits `(wilo_fld_Point_x p)`.

3. **ADTs (`deftype Tree [a] (Leaf) (Node (Tree a) a (Tree a))`):**
   ```smt2
   (declare-datatypes ((WiloADT_Tree_i64 0))
     (((wilo_ctor_Tree_i64_Leaf)
       (wilo_ctor_Tree_i64_Node
         (wilo_sel_Tree_i64_Node_0 WiloADT_Tree_i64)
         (wilo_sel_Tree_i64_Node_1 Int)
         (wilo_sel_Tree_i64_Node_2 WiloADT_Tree_i64)))))
   ```
   - Constructor names are qualified with the type name (`wilo_ctor_<Type>_<Variant>`) so selectors never collide across distinct types.
   - Testers use standard SMT-LIB 2.6 `((_ is wilo_ctor_Tree_i64_Node) t)` (supported identically by Z3 and cvc5).

### 2.3 Primitive Domain Invariants Inside Fields

Because `i32`, `i64`, and `char` are encoded as SMT `Int` in hybrid mode (RFC-21), fields of those types inside a datatype do not automatically restrict arbitrary SMT-chosen models to `[-2^63, 2^63 - 1]`. `datatypes.rs` generates a structural well-formedness predicate `wilo_wf_<Type>` for every emitted compound type:
- For `Point [^i64 x ^i64 y]`:
  ```smt2
  (define-fun wilo_wf_Point ((p WiloRec_Point)) Bool
    (and (wilo_in_i64 (wilo_fld_Point_x p))
         (wilo_in_i64 (wilo_fld_Point_y p))))
  ```
- For recursive ADTs, `wilo_wf_Tree` is asserted on function parameters and assumed on subterms extracted by `match` (see Section 4) so counterexamples never fabricate out-of-range `i64` values inside an ADT field.

---

## 3. Translating Exhaustive `match` Expressions

Wilo's typechecker (`src/typecheck/pattern.rs`) already guarantees that every `match` expression is exhaustive. `datatypes.rs` compiles `VExpr::Match { scrutinee, arms }` into deterministic nested `ite` terms (rather than SMT-LIB2's `(match ...)` syntax, which differs slightly between Z3 and cvc5 on nested/literal patterns and cannot directly match literals or guards):

For each arm `(pattern_i, body_i)`:
1. Recursively compile `pattern_i` against the scrutinee term `s` into:
   - `cond_i`: a conjunction of tester checks `((_ is C) sub)` and literal equalities `(= sub lit)`.
   - `bindings_i`: a list of `(VarId, selector_term)` bindings (`let`-bound before evaluating `body_i`).
2. Chain arms right-to-left:
   ```smt2
   (ite cond_0
     (let bindings_0 body_0)
     (ite cond_1
       (let bindings_1 body_1)
       ...
       (let bindings_last body_last)))
   ```
   Because exhaustiveness is statically proven, the final arm's condition `cond_last` is implicitly valid under `not(cond_0) && ... && not(cond_{k-1})` (and verified by an optional sanity check for unreachable arms if `VcKind::Unreachable` is emitted).

**Exact nested pattern example:**
```clojure
(match opt-pair
  [(Some (tuple 0 y)) y]
  [(Some (tuple x _)) x]
  [(None) 0])
```
Emits:
```smt2
(ite (and ((_ is wilo_ctor_Option_Some) s)
          (= (wilo_tup_0 (wilo_sel_Option_Some_0 s)) 0))
  (let ((wilo_y_v1 (wilo_tup_1 (wilo_sel_Option_Some_0 s)))) wilo_y_v1)
  (ite ((_ is wilo_ctor_Option_Some) s)
    (let ((wilo_x_v2 (wilo_tup_0 (wilo_sel_Option_Some_0 s)))) wilo_x_v2)
    0))
```

*(In `vcgen`, arm conditions also guard the path condition of any `VExpr::Check` inside each arm's body, so an array lookup inside `(Some idx)` automatically knows `((_ is Some) opt)`.)*

---

## 4. Encoding RFC-17 Type Invariants Without Matching Loops

A naive universally quantified axiom `(forall ((x T)) (Inv_T x))` is **unsound** during construction (it would assume `Inv_T` before proving the constructor satisfies it!) and triggers solver matching loops on recursive ADTs.

Instead, `datatypes.rs` uses **constructor-check / destructor-assume** discipline:
1. **At function entry & call return:** Assume `wilo_inv_<T>(x)` (and `wilo_wf_<T>(x)`) for every parameter `x: T` and every callee return value of type `T`.
2. **At every constructor site `(RecordCtor ...)` / `(VariantCtor ...)`:** `vcgen` inserts `VExpr::Check(VcKind::Invariant, wilo_inv_<T>(constructed), span)` — proving the invariant holds for every newly created value.
3. **At every `match` / `get` destructuring site:** When a value `x: T` is destructured into child field `f: U`, assume `wilo_inv_<U>(f)` and `wilo_wf_<U>(f)` as **ground (quantifier-free) assumptions** for that specific extracted term `f`.

Because assumptions are instantiated strictly on the finite set of ground terms actually constructed or destructured in the function body, recursive invariants (e.g. `OrderedTree`, `HashNode`) require **zero** unbounded quantifier instantiations and stay fast and predictable.

---

## 5. End-to-End Example

```clojure
(defrecord Range []
  [^i64 lo
   ^i64 hi]
  (invariant (<= lo hi)))

(defn ^pure range-len [^Range r] -> i64
  (requires (<= (- (get r hi) (get r lo)) 9223372036854775807))
  (ensures [n] (>= n 0))
  (match r
    [(Range lo hi) (- hi lo)]))
```

`datatypes.rs` emits `WiloRec_Range`, `wilo_inv_Range` (`(<= (wilo_fld_Range_lo r) (wilo_fld_Range_hi r))`), assumes `(wilo_inv_Range wilo_r)` at entry, lowers the `match` to selector `let`-bindings, and discharges `(>= (- hi lo) 0)` in `QF_DT`/`LIA` in `< 5ms`.

---

## 6. Verification Strategy

1. **SCC & declaration tests (`src/verify/smt/datatypes.rs`):**
   - Verifies topological ordering of nested records/tuples and single-block `declare-datatypes` emission for mutually recursive 2-type and 3-type ADT cycles.
   - Verifies unused types in a program are omitted from emitted `.smt2`.
2. **Pattern compilation tests:**
   - Nested tuples inside ADTs, overlapping literal + wildcard arms, single-arm record destructuring, and `Option`/`Result` chains verified against both `z3` and `cvc5`.
3. **Type invariant soundness tests (`tests/verify_datatypes.rs`):**
   - Invalid constructor call `(Range 10 5)` fails `VcKind::Invariant` with concrete counterexample.
   - Valid `range-len` succeeds using the assumed `Range` invariant.
   - Recursive `BST` / `List` invariant extraction verifies without solver timeout or quantifier loop.
4. **Domain well-formedness tests:**
   - Verifies a `defrecord` holding an `i32` field cannot produce a spurious counterexample with `field = 5000000000`.
