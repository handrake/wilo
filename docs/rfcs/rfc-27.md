# RFC-27: Modular Polymorphic Verification and Built-in Constraint Axioms (`Eq`, `Ord`, `Hash`, `Num`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-11 (`docs/rfcs/rfc-11.md`), RFC-19 (`docs/rfcs/rfc-19.md`), RFC-20 (`docs/rfcs/rfc-20.md`), RFC-21 (`docs/rfcs/rfc-21.md`)
- **Target:** Parametric once-per-`defn` verification with uninterpreted type-parameter sorts, built-in constraint axioms, and automatic monomorphic fallback (`src/verify/poly.rs`)

---

## 1. Summary

Wilo compiles polymorphism by full monomorphization starting from `main` (`src/lower/monomorphize.rs`). While monomorphization is ideal for unboxed WasmGC runtime performance, **verifying** generic code after monomorphization has three severe flaws:
1. **Cannot verify libraries standalone:** Generic modules like `std/option.wilo`, `std/vec.wilo`, `std/ordmap.wilo`, and `std/hashmap.wilo` have no `main` function and no concrete call sites—yet they are the highest-value verification targets!
2. **Redundant solver work:** A generic function like `ordmap-get` instantiated at `i64`, `str`, and `bytes` would be re-verified 3 times with identical proofs.
3. **Weaker guarantee:** Proving `vec-push` at `i64` does not prove it holds for arbitrary user records or nested ADTs.

RFC-27 introduces `src/verify/poly.rs`, enabling **parametric modular verification**: every generic `defn` (e.g., `forall (k: Ord) v. ...`) is verified **once** by encoding each quantified `TypeVarId` as an uninterpreted SMT sort and emitting sound algebraic axioms for its `Constraint` (`Any`, `Eq`, `Ord`, `Hash`, `Num`, `Int`, `Float`). When a generic function's proof genuinely depends on concrete bit-width or representation properties (e.g., `i32` vs `i64` bounds), `poly.rs` automatically falls back to verifying each allowed concrete instantiation (`I32`, `I64`, etc.).

### Goals
- Verify generic library modules (`std/option.wilo`, `std/vec.wilo`, `std/ordmap.wilo`, `std/hashmap.wilo`) **once**, without needing a `main` function or concrete call sites.
- Faithfully mirror Wilo's `Constraint::Prims(u16)` lattice (`src/types.rs`: `Any`, `Eq`, `Ord`, `Hash`, `Num`, `Int`, `Float`, plus arbitrary mask intersections).
- Soundly axiomatize `Eq`, `Ord`, `Hash`, and `Num` operations—carefully accounting for IEEE-754 `NaN` when `Float` is in the constraint mask!
- Automatically fall back to finite monomorphic case-splitting (`i32` / `i64` / `f32` / `f64`) when bit-width or overflow properties are required.

### Non-Goals
- Higher-kinded types or user-defined typeclasses/traits (Wilo only has built-in primitive constraints).
- Verifying polymorphic recursion (already forbidden by Wilo's Rank-1 HM typechecker).

---

## 2. Parametric Sort Encoding (`src/verify/poly.rs`)

For a generic `VerifyDefn` with type parameters `[(tv_0, c_0), ..., (tv_m, c_m)]`:

```rust
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolyStrategy {
    /// Verify once with an uninterpreted sort `WiloTyVar_<id>` + constraint axioms.
    Parametric,
    /// Case-split over every concrete `PrimType` permitted by `Constraint::Prims(mask)`.
    FiniteMonomorphize(Vec<PrimType>),
}
```

### 2.1 Uninterpreted Sorts (`Constraint::Any`, `Eq`, `Ord`, `Hash`)

Each parametric type variable `a` (`TypeVarId(id)`) is declared as a fresh 0-arity uninterpreted SMT sort:

```smt2
(declare-sort WiloTyVar_a 0)
```

Because `WiloTyVar_a` has no constructors and no extra assumptions beyond its constraint axioms, any VC proven `unsat` for `WiloTyVar_a` is **parametrically valid for every concrete Wilo type** satisfying that constraint (including tuples, records, ADTs, closures, arrays, and `unit` when `Constraint::Any`).

---

## 3. Built-in Constraint Axioms

Wilo's `Constraint` masks (`src/types.rs`) have subtle semantic edges—most importantly, `MASK_EQ` and `MASK_ORD` include `f32`/`f64` where `NaN != NaN`! `poly.rs` handles this soundly without unsoundly assuming reflexivity when floats are allowed:

### 3.1 `Constraint::EQ` vs Float-Free Equality (`Eq \ Float`)

- Declare `(declare-fun wilo_eq_a (WiloTyVar_a WiloTyVar_a) Bool)`.
- **Always valid axioms (even with floats):**
  - Symmetry: `(forall ((x A) (y A)) (= (wilo_eq_a x y) (wilo_eq_a y x)))`
  - Transitivity: `(forall ((x A) (y A) (z A)) (=> (and (wilo_eq_a x y) (wilo_eq_a y z)) (wilo_eq_a x z)))`
- **Reflexivity & Leibniz congruence (when `Float` is excluded, e.g., `Hash`, `Int`, `Ord ∩ Hash`):**
  - `wilo_eq_a` maps directly to SMT built-in `=` (reflexive, symmetric, transitive, congruent, zero extra quantifiers!).
- When `Float` *is* permitted (`Constraint::EQ` / `Constraint::ORD` unconstrained by `Hash`/`Int`), `wilo_eq_a` is kept distinct from SMT `=` (so `NaN` counterexamples are not missed!).

### 3.2 `Constraint::ORD`

- Declare `(declare-fun wilo_lt_a (WiloTyVar_a WiloTyVar_a) Bool)` with derived `<=`, `>`, `>=` (matching `wilo_lt_a` and `wilo_eq_a`).
- **Strict weak order axioms:**
  - Irreflexivity: `(forall ((x A)) (not (wilo_lt_a x x)))`
  - Asymmetry: `(forall ((x A) (y A)) (=> (wilo_lt_a x y) (not (wilo_lt_a y x))))`
  - Transitivity: `(forall ((x A) (y A) (z A)) (=> (and (wilo_lt_a x y) (wilo_lt_a y z)) (wilo_lt_a x z)))`
- **Totality (trichotomy):** `(forall ((x A) (y A)) (or (wilo_lt_a x y) (wilo_eq_a x y) (wilo_lt_a y x)))` emitted when `Float` is excluded (or guarded by `(and (wilo_eq_a x x) (wilo_eq_a y y))`—non-NaN—when `Float` is included, which holds identically for `i32`, `i64`, `char`, `str`, `bytes`, and non-NaN `f32`/`f64`!).

### 3.3 `Constraint::HASH` (RFC-11)

Because `MASK_HASH` (`src/types.rs:24`) explicitly excludes `f32` and `f64`, equality on any `Hash` key is exact SMT `=`:
- Declare `(declare-fun wilo_hash_a (WiloTyVar_a) Int)`.
- **Range invariant:** `(forall ((x A)) (wilo_in_i64 (wilo_hash_a x)))`.
- **Functional congruence:** Guaranteed automatically by SMT uninterpreted function congruence (`(= x y) ==> (= (wilo_hash_a x) (wilo_hash_a y))`), with **zero** quantifier overhead!
- Crucially, `wilo_hash_a` is *not* assumed injective—so `std/hashmap.wilo` proofs must handle hash collisions (`HashCollision`) soundly!

### 3.4 `Constraint::INT`, `Constraint::FLOAT`, `Constraint::NUM`

Because `MASK_INT` has only **2** concrete members (`i32`, `i64`), `MASK_FLOAT` has **2** (`f32`, `f64`), and `MASK_NUM` has **4** (`i32`, `i64`, `f32`, `f64`), `poly.rs` can either:
1. Use abstract ring/ordered-field axioms for simple algebraic specs, **or**
2. Select `PolyStrategy::FiniteMonomorphize` (see Section 4) whenever the VC checks overflow (`VcKind::IntOverflow`), division (`VcKind::DivByZero`), bitwise operations, or concrete bounds.

---

## 4. Automatic Monomorphic Specialization Fallback

For any `TypeVarId` whose `Constraint` is a small finite primitive mask (`<= 4` allowed `PrimType`s, i.e. `Int`, `Float`, `Num`, or single-prim masks):
1. If the function's VCs contain width-dependent obligations (`IntOverflow`, bitwise ops, narrowing casts, or float-exact operations), `poly.rs` automatically chooses `PolyStrategy::FiniteMonomorphize(allowed_prims)` and generates one VC per concrete primitive (e.g., `abs[i32]` and `abs[i64]`).
2. Otherwise, `poly.rs` verifies parametrically once. If a parametric VC over a finite `Constraint::Prims` returns `Sat` or `Unknown` solely because of missing concrete primitive properties, `--poly-fallback` (enabled by default for `Int`/`Num`/`Float`) retries finite case-splitting before reporting a counterexample.

*Soundness invariant:* For any `Constraint::Prims(m)`, proving a VC for every `p ∈ m` is logically **equivalent** to proving it for all valid Wilo instantiations of that type variable.

---

## 5. Alternatives Considered & Compiler Module Impacts

### 5.1 Alternatives Considered
1. **Verifying after `src/lower/monomorphize.rs`:**
   - Cannot verify generic libraries (`std/vec.wilo`, `std/ordmap.wilo`, `std/hashmap.wilo`) without a `main` driver, duplicates proofs for every instantiation, and misses bugs for uninstantiated type combinations.
2. **Assuming `(= x x)` unconditionally for `Constraint::EQ`:**
   - Unsound for `f32`/`f64`, which belong to `MASK_EQ` and `MASK_ORD` in `src/types.rs` and violate reflexivity on `NaN`. Separating float-allowing `wilo_eq_a` from float-free `=` preserves full soundness with zero overhead on `Hash`/`Int` keys.

### 5.2 Compiler Module Impacts
- `src/verify/poly.rs`: Defines `PolyStrategy`, uninterpreted sort declaration, constraint-mask axiom emitter (`Any`, `Eq`, `Ord`, `Hash`, `Num`, `Int`, `Float`, and arbitrary intersections), and finite monomorphic specialization fallback.
- `src/verify/smt/emit.rs`: Integrates `poly.rs` sort/axiom generation before per-obligation VC emission.
- `src/main.rs`: Adds `--no-poly-fallback` diagnostic flag (fallback enabled by default).

---

## 6. End-to-End Example

Verifying a generic binary-search helper and `std/hashmap.wilo`'s lookup contract **once** for all valid key/value types:

```clojure
;; Verified once for arbitrary (k: Hash) and arbitrary v (including unit/closures/ADTs)
(defn ^pure hash-consistent [k1 k2]
  (requires (= k1 k2))
  (ensures [ok] (= ok true))
  (= (hash k1) (hash k2)))

;; Verified via FiniteMonomorphize([i32, i64]) because of IntOverflow on (- x)
(defn ^pure safe-neg [x]
  (requires (and (> x -2147483648) (> x -9223372036854775808))) ;; or type-specific
  (ensures [r] (= (+ r x) 0))
  (- 0 x))
```

In `hash-consistent`, `k` gets uninterpreted sort `WiloTyVar_k`, `=` uses exact SMT `=`, `hash` uses uninterpreted `wilo_hash_k`, and Z3 proves `(= (wilo_hash_k k1) (wilo_hash_k k2))` in `< 2ms` with zero quantifiers.

---

## 7. Verification Strategy

1. **Constraint axiom unit tests (`src/verify/poly.rs`):**
   - Verifies `Constraint::Any`, `Eq`, `Ord`, `Hash`, `Ord ∩ Hash`, `Int`, `Float`, and `Num` select the expected `PolyStrategy` and emit exact expected axioms.
2. **Float `NaN` soundness tests (`tests/verify_poly.rs`):**
   - Verifies that a generic `forall (a: Eq). (defn bad-refl [x] (ensures [r] (= r true)) (= x x))` is **rejected** (since `f64` satisfies `Eq` and `NaN != NaN`), while adding a `Hash` or `Int` constraint allows `(= x x)` to verify!
3. **`Hash` collision soundness test:**
   - Verifies that assuming `(= (hash k1) (hash k2))` does **not** prove `(= k1 k2)` (catching missing key-equality checks in `HashMap`).
4. **Finite monomorphization fallback tests:**
   - Verifies a generic `Int` function (`(+ x 1)`) detects `i32` overflow at `2147483647i32` even if `2147483647` does not overflow `i64`.
5. **Standalone library verification:**
   - Verifies `std/option.wilo` and generic `OrdMap`/`HashMap` helpers with `wilo verify` directly without any `main` function.
