# RFC-2: Compound Data (Tuples, Records, ADTs) & Pattern Matching

- **Status:** Implemented
- **Date:** 2026-12-17
- **Depends on:** RFC-1 (`docs/rfcs/rfc-1.md`)
- **Target:** WebAssembly Text Format (`.wat`) with WasmGC (`rec`, `sub`, `struct`, `br_on_cast`) + `tail-call`, executed via `wasmtime`

---

## 1. Summary

RFC-2 extends Wilo's Milestone 1 core with purely immutable, unboxed compound data types—**tuples**, **nominal records (`defrecord`)**, **algebraic data types (`deftype`)** (including generic and recursive ADTs such as `Option`, `List`, and `Tree`), field access (`get`), and exhaustive **pattern matching (`match`)** compiled directly to WasmGC struct hierarchies and `br_on_cast` dispatch.

### Goals (Milestone 2)
- Structural **tuples** of arity ≥ 2 with compile-time indexed field access `(get t 0)` and destructuring.
- Nominal **records** via `(defrecord Name [type-params...] [^T field ...])` with positional constructors, named field access `(get r field)`, and pattern destructuring.
- Nominal **algebraic data types (ADTs)** via `(deftype Name [type-params...] (Variant T1 T2 ...) ...)`, supporting generic and recursive types.
- First-class constructors: record and ADT variant constructors behave like functions (direct `struct.new` on call, zero-capture closure wrapper when passed as a value).
- Recursive **pattern matching (`match`)** with wildcard, variable, literal, tuple, record, and ADT variant patterns, compile-time exhaustiveness checking, and tail-call propagation into all arms.
- Zero boxing and continued elision of zero-sized `unit` fields in all compound structs.
- Unboxed WasmGC lowering using a unified module `rec` group (supporting arbitrary recursion across ADTs, records, tuples, and closures) and tag-free `br_on_cast` variant dispatch.

### Non-Goals (Deferred to Future RFCs)
- Structural `Eq`/`Ord` derivation for compound types (deferred; use `match` or helper `defn`s for now).
- Mutable struct fields or functional record update syntax.
- Destructuring directly inside `let` or `defn` parameter vectors (use `match` or `get` in M2).
- Strings, arrays/vectors, and local `letrec` (RFC-3).
- Macros (RFC-4).

---

## 2. Language Surface

### 2.1 Tuples
Tuples are structural, immutable product values of arity ≥ 2 (0-tuple is `nil`/`unit`; 1-tuple is a parse error).

```clojure
;; Construction
(tuple 10 true \a)

;; Type syntax
(tuple i64 bool char)

;; Compile-time indexed access (0-based integer literal index)
(get p 0)
(get p 1)
```

### 2.2 Records (`defrecord`)
Records are top-level nominal product types. Type parameters are optional; when omitted, the field vector follows the record name directly.

```clojure
;; Non-generic record
(defrecord Point [^i64 x ^i64 y])

;; Generic record
(defrecord Pair [a b] [^a first ^b second])

;; Construction (positional constructor named after the record)
(Point 3 4)
(Pair 42 true)

;; Type syntax
Point
(Pair i64 bool)

;; Named field access
(get pt x)
(get pr second)
```

- Top-level `defrecord` names must be unique across all `defrecord`/`deftype` names and cannot collide with built-in type names (`i32`, `i64`, `f32`, `f64`, `bool`, `char`, `unit`, `fn`, `tuple`).
- Record constructor names must not collide with `defn` names, built-in operators, or other constructors.
- Field names must be unique within a record.

### 2.3 Algebraic Data Types (`deftype`)
ADTs are top-level nominal sum types with one or more variants. Each variant declares its constructor name followed by zero or more field type expressions.

```clojure
;; Non-generic ADT
(deftype Shape
  (Circle f64)
  (Rect f64 f64)
  (Empty))

;; Generic ADT
(deftype Option [a]
  (None)
  (Some a))

;; Generic recursive ADT
(deftype List [a]
  (Nil)
  (Cons a (List a)))

;; Construction (all variants are called as constructors, including 0-arg variants)
(None)
(Some 42)
(Cons 1 (Cons 2 (Nil)))
```

- Variant constructor names live in the top-level value namespace and must be unique across all variants, records, `defn`s, and built-ins.
- All constructors—including 0-arg variants like `(None)` and `(Nil)`—are invoked with parentheses, avoiding any ambiguity between nullary constructors and variable bindings in expressions and `match` patterns.
- Recursive and mutually recursive ADTs/records (including cycles through closures) are supported.

### 2.4 Pattern Matching (`match`)
`match` evaluates a scrutinee expression once and tests bracketed `[pattern body...]` arms top-to-bottom. Each arm body is an implicit `do` block.

```clojure
(defn sum-list [xs acc]
  (match xs
    [(Nil) acc]
    [(Cons h t) (sum-list t (+ acc h))]))

(defn head-or [xs default]
  (match xs
    [(Cons h _) h]
    [(Nil) default]))

(defn nested-example [opt]
  (match opt
    [(Some (tuple 0 y)) y]
    [(Some (tuple x y)) (+ x y)]
    [(None) 0]))
```

**Supported patterns (arbitrarily nested):**
- `_` — wildcard (matches anything without binding)
- `x` — variable binder (matches anything and binds `x` in the arm body; duplicate binders in the same pattern are a compile error)
- Literals — integers (`0`, `42i32`, `-1`), floats (`1.5`, `0.0f32`), booleans (`true`, `false`), characters (`\a`), and `nil`
- `(tuple p0 p1 ...)` — tuple destructuring
- `(RecordName p0 p1 ...)` — positional record destructuring
- `(VariantName p0 p1 ...)` — ADT variant match and destructuring

### 2.5 Reserved Words Update
Additional reserved special forms in call-head position: `defrecord`, `deftype`, `tuple`, `get`, `match`.

---

## 3. Type System Extensions

### 3.1 New Types
- **Tuple:** `(tuple T0 T1 ... Tn)` (structural; unifies elementwise when arities match).
- **Named nominal type:** `Name` or `(Name T0 ... Tk)` (nominal; unifies iff type names and arities match, unifying type arguments elementwise).

### 3.2 Built-in Constraints
- Built-in constraints (`Num`, `Int`, `Float`, `Ord`, `Eq`) continue to apply strictly to primitive types; unifying a constrained type variable with a tuple or nominal type is a type error.
- Unconstrained type variables (`Any`) unify freely with tuples, records, and ADTs, enabling fully polymorphic functions over compound data (e.g. `(defn map-option [f opt] ...)`).

### 3.3 Constructors & Field Access
- Record constructor `R` with type params `[a1 ... ak]` and fields `[F1 ... Fm]` has polymorphic scheme:
  `forall a1 ... ak. (fn [F1 ... Fm] (R a1 ... ak))`.
- ADT variant constructor `V` of `T [a1 ... ak]` with payload types `[F1 ... Fm]` has polymorphic scheme:
  `forall a1 ... ak. (fn [F1 ... Fm] (T a1 ... ak))`.
- `(get expr idx)` on a tuple requires `expr` to unify with a concrete-arity tuple (known at typechecking time from annotations, constructors, or upstream unification) with `0 <= idx < arity`.
- `(get expr field)` on a record requires `expr`'s resolved type to be a `defrecord` containing `field`, substituting the record's type arguments into the field type.

### 3.4 Pattern Checking & Exhaustiveness
- Each pattern unifies with the scrutinee type; literal patterns follow the same constrained inference rules as literal expressions (e.g., `0` unifies with `Int`, `\a` with `char`).
- All arm bodies unify to a common result type `R`.
- **Exhaustiveness:** Checked statically via a recursive pattern-matrix usefulness check:
  - ADTs must cover every variant (and exhaustively cover each variant's payload types), or include an irrefutable catch-all arm (`_` / variable).
  - `bool` must cover both `true` and `false`, or include a catch-all arm.
  - Tuples, records, and `unit` are exhaustive when their sub-patterns are exhaustive.
  - Infinite primitive domains (`i32`, `i64`, `f32`, `f64`, `char`) and functions require a catch-all arm.
  - Non-exhaustive `match` expressions are rejected at compile time with a diagnostic error.

---

## 4. Monomorphization & WasmGC Lowering

### 4.1 Unified Module `rec` Group
To support recursive ADTs (`List`, `Tree`), mutually recursive ADTs/records, and recursive cycles involving closures (e.g., `(deftype Stream [a] (Step a (fn [] (Stream a))))`), all WasmGC type definitions in a module are emitted inside a single `(rec ...)` group ordered with supertypes before subtypes:

1. Closure base structs (`$clo_N`) and closure function signatures (`$fn_N`)
2. Tuple structs: `(type $tup_K (struct (field $f0 T0) ...))`
3. Record structs: `(type $rec_R (struct (field $f0 T0) ...))`
4. ADT base structs: `(type $adt_A (sub (struct)))`
5. ADT variant subtypes: `(type $adt_A_vJ (sub final $adt_A (struct (field $f0 T0) ...)))`
6. Closure subtypes: `(type $clo_sub_M (sub final $clo_N (struct ...)))`

During monomorphization, nominal `RecordId` and `AdtId` entries are interned **before** lowering their field types so recursive type instantiations terminate in O(1) without infinite recursion.

### 4.2 Zero-Sized `unit` Elision
- `unit` fields in tuples, records, and ADT variants are omitted from WasmGC struct definitions.
- Constructors evaluate all arguments left-to-right (preserving side effects of `unit` arguments) before emitting `struct.new`.
- `(get expr field)` where the field type is `unit` evaluates `expr`, drops the reference, and produces 0 stack values.
- `match` returning `unit` emits `(block $match_end ...)` with no `(result ...)` clause.

### 4.3 Constructors as First-Class Values
- Direct calls `(Point 1 2)` or `(Cons h t)` emit `struct.new` directly with zero function-call overhead.
- Record or ADT constructors used as values (e.g. `(apply Some 42)`) synthesize a monomorphized zero-capture closure wrapper whose body executes `struct.new`.

### 4.4 Pattern Matching via `br_on_cast`
A `match` expression lowers to an outer result block `$match_end` containing one failure block `$arm_fail_i` per arm and a final `unreachable`:

```wat
(block $match_end (result <R>)
  (block $arm_fail_0
    ;; test pattern 0 against scrutinee; jump to $arm_fail_0 on mismatch
    ;; bind variables, emit arm 0 body (inheriting tail position)
    br $match_end
  )
  (block $arm_fail_1
    ...
  )
  unreachable
)
```

- **Variant tests** use WasmGC `br_on_cast` (no manual tag field):
  ```wat
  (block $cast_ok (result (ref $adt_A_vJ))
    (br_on_cast $cast_ok (ref $adt_A) (ref $adt_A_vJ)
      (ref.as_non_null (local.get $target)))
    drop
    br $arm_fail_i)
  local.set $casted
  ```
  Nested sub-patterns then project fields from `$casted` with `struct.get $adt_A_vJ $f<j>` and continue testing recursively, branching to the same `$arm_fail_i` on any nested mismatch.
- **Tuple and record patterns** project fields directly via `struct.get` without runtime casts.
- **Literal patterns** emit primitive inequality (`i32.ne`, `i64.ne`, `f32.ne`, `f64.ne`) + `br_if $arm_fail_i`.
- **Tail calls:** Each arm's final body expression inherits the `match`'s tail-call context, emitting `return_call` / `return_call_ref` directly inside the arm.
- **Nullable GC locals:** All GC-reference locals (scrutinees, bound pattern variables, casted variant locals) use `(ref null $T)` with `ref.as_non_null` on read for universal WasmGC validation.

---

## 5. End-to-End Example

```clojure
(deftype List [a]
  (Nil)
  (Cons a (List a)))

(defrecord Pair [a b] [^a first ^b second])

(defn sum-acc [xs acc]
  (match xs
    [(Nil) acc]
    [(Cons h t) (sum-acc t (+ acc h))]))

(defn map-list [f xs]
  (match xs
    [(Nil) (Nil)]
    [(Cons h t) (Cons (f h) (map-list f t))]))

(defn main []
  (let [xs (Cons 1 (Cons 2 (Cons 3 (Nil))))
        ys (map-list (fn [x] (* x 10)) xs)
        p (Pair (sum-acc ys 0) (tuple \O \K))]
    (if (= (get p first) 60)
      (do
        (print-char (get (get p second) 0))
        (print-char (get (get p second) 1))
        (print-char \newline))
      nil)))
```

---

## 6. Verification Strategy

1. **Unit & compile-error tests:** Tuple/record/ADT parsing, generic unification, invalid field/index access, duplicate constructor/field errors, non-exhaustive `match` errors (missing variant, missing `bool`, missing wildcard on `i64`), and duplicate pattern binder errors.
2. **Wasmtime end-to-end tests (`wasmtime run -W gc=y,function-references=y,tail-call=y`):**
   - Tuples (`tuple`, `get`, destructuring)
   - Non-generic & generic records (`defrecord`, `get`, destructuring, first-class record constructor)
   - Generic recursive ADTs (`Option`, `List`, binary `Tree`) with `map` / `fold` / tail-recursive `sum`
   - Deeply nested patterns (`(Cons (Some (tuple 1 x)) _)`) with backtracking across arms
   - Mutually recursive ADTs / records and closures inside ADT variants (testing the unified `rec` group)
   - Zero-sized `unit` fields inside tuples, records, and ADT variants
   - Tail-call stress test over a 100,000-element linked list
