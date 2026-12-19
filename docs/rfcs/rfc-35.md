# RFC-35: Liquid-Style Refinement Types (`refine` / `defrefine`) as Post-HM Subtype Obligations

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-15 (`docs/rfcs/rfc-15.md`), RFC-17 (`docs/rfcs/rfc-17.md`), RFC-19 (`docs/rfcs/rfc-19.md`), RFC-20 (`docs/rfcs/rfc-20.md`)
- **Target:** Post-HM refinement type checker (`src/verify/refine.rs`) supporting `(refine [x T] pred)` and `defrefine` aliases, path-sensitive refinement environments, and SMT subtype VCs erased before lowering

---

## 1. Summary

Writing repetitive `(requires ...)` and `(ensures ...)` clauses for domain invariants—such as non-negative lengths (`>= x 0`), 5-bit HAMT slot indices (`0 <= s < 32`), non-empty arrays, or valid indices into a specific array—quickly becomes verbose across function boundaries, record fields, and helper utilities.

Liquid-style refinement types (`{x: T | P(x)}`) attach lightweight logical predicates directly to types so invariants travel automatically with values, parameters, return types, and record fields. However, integrating dependent refinement subtyping directly into Hindley-Milner type inference would complicate unification, break principal types, and bloat `src/typecheck/infer.rs`.

Following **RFC-10's post-HM architectural discipline**, RFC-35 introduces refinement types strictly as a **post-HM verification pass** in **`src/verify/refine.rs`**:

1. **Syntax:** Inline refinements `(refine [x T] pred)` and named refinement aliases `(defrefine Name [x T] pred)` (including parameterized dependent aliases like `(defrefine ValidIndex [i i64 a (array T)] (and (<= 0 i) (< i (array-len a))))`).
2. **Untouched HM inference:** During `src/typecheck/infer.rs`, `(refine [x T] pred)` erases to its base Wilo type `T` for HM unification, constraint solving (`Num`/`Eq`/`Ord`/`Hash`), and monomorphization.
3. **Path-sensitive post-HM subtype checking (`src/verify/refine.rs`):** Walks the typed AST tracking a refinement environment `Γ` (refined variable bindings + `if`/`match` branch guards), checks every subtype obligation `Γ ⊢ {x: T | P} <: {x: T | Q}` by emitting the SMT implication `Γ ∧ P ⊢ Q` through `vcgen.rs`, and integrates seamlessly with RFC-14 contracts and RFC-17 record/ADT invariants.
4. **Complete erasure:** Refinements vanish completely before `src/lower/`, producing identical unboxed WasmGC primitives (`i64`, `(ref $arr_N)`).

### Goals
- Keep `src/typecheck/infer.rs` simple, principal, and Rank-1 HM—zero refinement unification or dependent type inference inside HM.
- Make common domain types (`Nat`, `Pos`, `BitSlot`, `Percent`, `NonEmptyArray`, `ValidIndex`) concise, reusable, and self-documenting.
- Automatically check subtype obligations at function calls, returns, `let` annotations, record/ADT construction, and `as` casts.
- Propagate path-sensitive guards across `if`, `match`, `and`/`or`, and `let` bindings so checks like `(if (>= x 0) (use-nat x) 0)` verify with zero redundant casts.

### Non-Goals
- Automatic Liquid-type predicate abstraction / Horn-clause (Fixpoint/Spacer) inference of unannotated refinement templates (Phase 3 checks explicit refinements and propagates concrete singleton/path facts; liquid qualifier inference may be explored in a future RFC).
- Refinement polymorphism over arbitrary predicates (abstract refinement types like `<p :: a -> Bool>`).
- Changing runtime representation or adding runtime validation checks for refinements (refinements are verified statically; use explicit runtime `(assert ...)` at untrusted boundaries).

---

## 2. Language Surface

### 2.1 Inline Refinement Types

Anywhere a type annotation is permitted (`defn` parameters and return type, `let`/`letrec` binding annotations, `defrecord` fields, `deftype` constructor fields, `(as T expr)`):

```clojure
(refine [x T] pred)
```

- `x` is the refinement value binder (bound with base type `T` inside `pred`).
- `pred` is a pure specification expression of type `bool` (RFC-15) that may reference `x`, earlier parameters in the same signature (dependent parameter lists), earlier fields in the same `defrecord`, and any in-scope immutable bindings.
- `T` may itself be a primitive (`i64`, `i32`, `int`, `bool`, `str`, `bytes`), `(array U)`, `(tuple ...)`, or a `defrecord`/`deftype`. Refinements on `T` may nest (conjoined automatically).

### 2.2 Named Refinement Aliases (`defrefine`)

Top-level `(defrefine ...)` defines reusable refinement aliases—either simple or parameterized over values and/or type variables:

```clojure
;; Simple value refinements
(defrefine Nat [x i64] (>= x 0))
(defrefine Pos [x i64] (> x 0))
(defrefine BitSlot [s i64] (and (<= 0 s) (< s 32)))
(defrefine Byte [b i32] (and (<= 0i32 b) (<= b 255i32)))

;; Polymorphic refinement alias
(defrefine NonEmptyArray [a] [xs (array a)] (> (array-len xs) 0))

;; Dependent refinement alias referencing another value in scope
(defrefine ValidIndex [a] [i i64 xs (array a)]
  (and (<= 0 i) (< i (array-len xs))))
```

Usage in function signatures and records:

```clojure
(defn ^total safe-div [^i64 num ^Pos den] -> i64
  (/ num den))

(defn ^total hamt-bit-mask [^BitSlot slot] -> i32
  (shl 1i32 (i64->i32 slot)))

(defn ^total array-first [^(NonEmptyArray a) xs] -> a
  (array-get xs 0))

(defn ^total get-unchecked [^(array a) xs ^(ValidIndex a xs) i] -> a
  (array-get xs i))
```

*(Note on syntax for dependent aliases: in `(ValidIndex a xs)`, the refined value `i` is the annotated parameter itself, while `a` is the type argument and `xs` is the extra value dependency specified in the signature.)*

---

## 3. Post-HM Subtype Checking (`src/verify/refine.rs`)

### 3.1 Phase Separation (Post-HM Discipline)

```text
Source (.wilo)
  → src/parser.rs          (parses `refine` & `defrefine` AST nodes)
  → src/typecheck/infer.rs (expands `defrefine` base types; erases `refine` predicates during HM unification;
                            typechecks refinement predicates in spec mode after base types are resolved)
  → src/verify/refine.rs   (path-sensitive refinement propagation & subtype VC generation)
  → src/verify/vcgen.rs    (combines refinement VCs with contract/safety VCs → SMT)
  → src/verify/erase.rs    (strips all refinement metadata)
  → src/lower/             (unchanged monomorphization & WasmGC lowering)
```

Because `src/typecheck/infer.rs` only sees the erased base type `T`, all existing HM guarantees (decidable inference, zero annotation requirement for unrefined code, `Constraint::Prims(u16)`, monomorphization) remain 100% intact.

### 3.2 Refinement Typing & Subtyping Rules

Every expression `e` of base type `T` receives a refined type `{ν: T | φ(ν)}` in context `Γ`:

1. **Selfification (Singleton Refinement):**
   - A literal `42 : i64` gets `{ν: i64 | ν = 42}`.
   - A variable `x : T` gets `{ν: T | ν = x}` (while `x`'s own declared refinement `P(x)` already resides in `Γ`).
   - A pure primitive operation `(+ e1 e2)` gets `{ν: i64 | ν = (+ v1 v2)}` (subject to RFC-20 overflow checks).
2. **Subtype Obligation (`Γ ⊢ {ν: T | P(ν)} <: {ν: T | Q(ν)}`):**
   Emits the SMT VC:
   ```smt2
   ;; Under path condition Γ (all in-scope variable refinements + branch guards):
   (assert (forall ((nu T)) (not (=> P(nu) Q(nu)))))
   ;; Equivalently for a concrete term `e` with value `v`:
   ;; Γ ∧ (v = encode(e)) ∧ P(v) ⊢ Q(v)
   ```
3. **Structural Subtyping for Compound Types:**
   - **Tuples:** Component-wise covariant: `(tuple T1 T2) <: (tuple U1 U2)` iff `T1 <: U1` and `T2 <: U2`.
   - **Arrays:** `(array {ν: T | P}) <: (array {ν: T | Q})` iff under `Γ`, `∀i. 0 <= i < len(a) ==> P(a[i]) ==> Q(a[i])` (covariant because Wilo arrays are purely immutable!).
   - **Functions:** Contravariant in parameters, covariant in return type (desugaring cleanly to RFC-34 `call-requires` / `call-ensures`).
4. **Path Sensitivity (`if` and `match`):**
   - In `(if c e_then e_else)`: check `e_then` under `Γ, c = true` and `e_else` under `Γ, c = false`.
   - In `(match s [(C x1 ... xk) body])`: check `body` under `Γ, s = C(x1, ..., xk)` plus any field refinements declared on constructor `C` of `deftype` (connecting directly with RFC-17 type invariants).
5. **Interaction with `requires` / `ensures`:**
   - A parameter `^Nat x` in `defn` is equivalent to adding `(>= x 0)` to `requires` (and checking `(>= arg 0)` at every call site).
   - A return annotation `-> Pos` is equivalent to adding `(ensures [res] (> res 0))`.
   - Users can freely mix refinements with full `(requires ...)`/`(ensures ...)` clauses on the same function.

---

## 4. Compiler Module Impacts

1. **`src/ast.rs` & `src/parser.rs`:**
   - Add `TopLevel::DefRefine(DefRefine)`.
   - Add `TypeExpr::Refine { binder: String, base: Box<TypeExpr>, pred: Box<Spanned<Expr>> }` and dependent type-application value arguments.
2. **`src/typecheck/infer.rs`:**
   - Maintain a `defrefine` table mapping alias names to `(type_params, value_params, binder, base_type, pred)`.
   - Erase `TypeExpr::Refine` to `base` during HM unification; typecheck every `pred` as `bool` in spec mode once base types are inferred.
   - Reject circular `defrefine` chains at compile time.
3. **`src/verify/refine.rs` (new):**
   - Implements bidirectional refinement synthesis/checking over `TypedProgram`.
   - Tracks path-sensitive `Γ` across `let`, `if`, `match`, `defn`, and `letrec`.
   - Emits `SubtypeVC` obligations into `src/verify/vcgen.rs` with clear counterexample-ready spans (`"expected refinement BitSlot: (and (<= 0 s) (< s 32))"`).
4. **`src/verify/erase.rs`:** Drop `DefRefine` items and refinement annotations before `src/lower/`.

---

## 5. End-to-End Example

```clojure
;; Run verification: wilo verify examples/refinements.wilo
;; Run executable:   wilo run examples/refinements.wilo

(defrefine Nat [x i64] (>= x 0))
(defrefine BitSlot [s i64] (and (<= 0 s) (< s 32)))
(defrefine NonEmptyArray [a] [xs (array a)] (> (array-len xs) 0))
(defrefine ValidIndex [a] [i i64 xs (array a)]
  (and (<= 0 i) (< i (array-len xs))))

(defn ^total hamt-slot [^i64 hash-val ^Nat shift] -> BitSlot
  ;; `(bit-and ... 31)` is statically proven to satisfy `0 <= s < 32`
  (bit-and (shr-u hash-val shift) 31))

(defn ^total hamt-bit [^BitSlot slot] -> i32
  (shl 1i32 (i64->i32 slot)))

(defn ^total safe-get [^(array a) xs ^(ValidIndex a xs) i] -> a
  ;; Bounds check VC is discharged directly from `ValidIndex`
  (array-get xs i))

(defn ^total clamp-index [^i64 raw ^(NonEmptyArray a) xs] -> (ValidIndex a xs)
  (let [n (array-len xs)]
    (if (< raw 0)
      0
      (if (>= raw n)
        (- n 1)
        raw))))

(defn main []
  (let [xs (array 10 20 30 40)
        idx (clamp-index 99 xs)
        s   (hamt-slot 123456 5)]
    (assert (= (safe-get xs idx) 40))
    (assert (!= (hamt-bit s) 0i32))
    (println "RFC35_OK")))
```

---

## 6. Verification Strategy

1. **Refinement checker tests (`tests/verify_refine.rs`):**
   - Accepts `Nat`, `Pos`, `BitSlot`, `NonEmptyArray`, `ValidIndex`, nested refinements, and path-sensitive narrowing across `if` and `match`.
   - Verifies array covariance (`(array Pos) <: (array Nat)`).
   - Verifies `defrecord` fields with refinement types enforce invariants on construction and provide assumptions on field reads (`(get r field)`).
   - Negative tests:
     - Rejects passing `-1` to `^Nat`, `32` to `^BitSlot`, empty `(array)` to `^(NonEmptyArray i64)`, or unchecked index to `^(ValidIndex i64 xs)`.
     - Rejects circular `defrefine` definitions and impure expressions inside refinement predicates.
     - Rejects ill-typed refinement predicates (e.g., `(defrefine Bad [x i64] (+ x 1))` not returning `bool`).
2. **HM & codegen invariance tests:**
   - Confirms unrefined Wilo programs compile with zero overhead and identical HM inference errors.
   - Confirms `examples/refinements.wilo` emits identical `.wat` to the unrefined version and prints `RFC35_OK` in `wasmtime`.
