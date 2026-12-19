# RFC-13: Purity and Totality Effect Discipline (`^pure`, `^total`, Trap and I/O Stratification)

- **Status:** Implemented
- **Date:** 2026-12-19
- **Depends on:** RFC-1 (`docs/rfcs/rfc-1.md`), RFC-3 (`docs/rfcs/rfc-3.md`), RFC-8 (`docs/rfcs/rfc-8.md`), RFC-9 (`docs/rfcs/rfc-9.md`), RFC-12 (`docs/rfcs/rfc-12.md`)
- **Target:** Three-level effect lattice (`PureTotal ⊑ PurePartial ⊑ Effectful`), post-HM effect inference/checking in `src/verify/effects.rs`, optional `^pure`/`^total` annotations, and purity enforcement for specification expressions

---

## 1. Summary

Deductive verification relies on a sharp boundary between **mathematical expressions** (referentially transparent, side-effect-free) and **effectful host computations** (stdout I/O, wall-clock reads, filesystem I/O, mutable `bytes-builder` state). Furthermore, verifying that a function can never trap in `wasmtime` requires distinguishing operations that are unconditionally total (`+`, `bit-and`, `array-len`) from operations that may trap on invalid arguments (`/`, `array-get`, `str-slice`, `assert`).

RFC-13 introduces a lightweight, **post-HM** effect discipline in `src/verify/effects.rs` with zero changes to Hindley-Milner type unification:

1. **Three-level effect lattice:** `PureTotal ⊑ PurePartial ⊑ Effectful`, where `join(a, b) = max(a, b)`.
2. **Complete built-in classification:** Every compiler built-in in `src/typecheck/builtin.rs` (plus RFC-9's `fs--*` built-ins) is assigned a precise effect level.
3. **Optional annotations (`^pure`, `^total`):** Users may annotate `defn` and `letrec` bindings to enforce purity or totality guarantees; unannotated functions have their effect inferred automatically.
4. **Specification purity gate:** Specification expressions (`requires`, `ensures`, `invariant`, `defspec`, `ghost`) must never invoke `Effectful` operations.

### Goals (Milestone 13)
- Keep Hindley-Milner type inference (`src/typecheck/infer.rs`) completely free of effect rows, effect polymorphism, or effect unification variables.
- Infer the exact effect of every `defn`, `letrec`, and closure expression via an SCC-ordered fixpoint pass in `src/verify/effects.rs`.
- Allow callers to mark functions `^pure` (no I/O or mutable builder state) or `^total` (pure and trap-free / terminating, with partial ops permitted only when verified safe by RFC-18).
- Emit clear, source-spanned diagnostics identifying the exact offending call site or built-in when an effect constraint is violated.

### Non-Goals (Deferred to Future RFCs)
- Full effect polymorphism in function types (e.g., `(fn [a] !e b)` or row-polymorphic effect variables in HM).
- Fine-grained capability tracking (separating `ConsoleIO` vs `ClockIO` vs `FsIO` vs `BuilderMut`).
- Automated termination proofs for recursive `^total` functions (Phase 3); RFC-13 records recursion status and flags unproved recursive `^total` functions for the verifier.
- Linear/uniqueness tracking of `bytes-builder` (RFC-10 / Phase 4).

---

## 2. Three-Level Effect Lattice

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Effect {
    /// Deterministic, no I/O, no mutable state, never traps, guaranteed to terminate.
    PureTotal = 0,
    /// Deterministic, no I/O, no mutable state, but may trap (e.g. div-by-zero, OOB)
    /// or diverge via unproved recursion.
    PurePartial = 1,
    /// Performs WASI I/O, reads nondeterministic clock, or mutates/observes `bytes-builder`.
    Effectful = 2,
}

impl Effect {
    pub fn join(self, other: Effect) -> Effect {
        self.max(other)
    }
}
```

Ordering: `PureTotal ⊑ PurePartial ⊑ Effectful`.

### 2.1 Built-in Effect Classification

Every variant of `Builtin` in `src/typecheck/builtin.rs` (and RFC-9 `fs--*`) is classified strictly by its actual WasmGC runtime behavior:

| Effect Level | Built-ins | Rationale |
| :--- | :--- | :--- |
| **`PureTotal`** | `+`, `-`, `*`, `neg`, `abs`, `min`, `max`; `=`, `!=`, `<`, `<=`, `>`, `>=`, `not`; `hash`; `bit-and`, `bit-or`, `bit-xor`, `bit-not`, `shl`, `shr-u`, `shr-s`, `rotl`, `rotr`, `clz`, `ctz`, `popcnt`; `sqrt`, `floor`, `ceil`, `trunc`, `nearest`; `i32->i64`, `i32->i64-u`, `i64->i32`, `i32->f32`, `i32->f64`, `i64->f32`, `i64->f64`, `f32->f64`, `f64->f32`, `f32->i32`, `f32->i64`, `f64->i32`, `f64->i64`, `char->i32`; `str-len`, `bytes-empty`, `bytes-len`, `bytes-from-str`, `bytes-valid-utf8?`, `array-len` | Wrapping integer ops, masked shifts, IEEE-754 float ops, saturating `trunc_sat` float-to-int conversions, and total metadata/read-only queries never trap or perform I/O. Note: `/` on `f32`/`f64` is also `PureTotal` (IEEE-754 produces `±Inf`/`NaN`). |
| **`PurePartial`** | `/` (on `i32`/`i64`), `%` (`Builtin::Rem`); `i32->char`; `assert`, `unreachable`; `str-byte-at`, `str-concat`, `str-slice`; `bytes-get`, `bytes-get-i32-le`, `bytes-get-i32-be`, `bytes-get-i64-le`, `bytes-get-i64-be`, `bytes-slice`, `bytes-concat`, `bytes-to-str`; `array-make`, `array-init` (joined with callback effect), `array-get`, `array-set`, `array-slice`, `array-concat`, `array-push`, `array-insert`, `array-remove` | Referentially transparent and deterministic, but may trap via `unreachable` or Wasm `i32/i64.div_s`/`rem_s` on invalid inputs, out-of-bounds indices, invalid UTF-8/Unicode scalars, or `i32::MAX` length overflow (exact VCs in RFC-18). |
| **`Effectful`** | `print-char`, `print-i64`, `print-str`, `println`, `clock-ns`; all `bytes-builder-*` (`new`, `with-capacity`, `zeroed`, `len`, `get`, `set*`, `push*`, `freeze`); all RFC-9 `fs--*` (`fs--last-errno`, `fs--open`, `fs--close`, `fs--read`, `fs--write`, `fs--pread`, `fs--pwrite`, `fs--sync`, `fs--size`, `fs--truncate`, `fs--remove`, `fs--rename`) | Performs observable WASI I/O, reads nondeterministic host time, or allocates/mutates/freezes stateful `bytes-builder` objects whose post-freeze state depends on evaluation order. |

*Note on `bytes-builder` encapsulation:* Although a function that allocates a local `bytes-builder`, populates it, and freezes it before returning is observationally pure, RFC-13 conservatively classifies all `bytes-builder-*` built-ins as `Effectful`. Scoped/encapsulated `bytes-builder` purity proofs are deferred to Phase 4 typestate verification.

---

## 3. Surface Syntax & AST Representation

### 3.1 Optional `^pure` and `^total` Modifiers

Annotations appear immediately before the function name in `defn` (and optionally before a binding name in `letrec`):

```clojure
(defn ^pure safe-div [^i64 a ^i64 b] -> i64
  (/ a b))

(defn ^total add1 [^i64 x] -> i64
  (+ x 1))

(defn helper [^i64 n] -> i64
  (letrec [^pure loop (fn [^i64 i ^i64 acc] -> i64
                        (if (= i 0) acc (loop (- i 1) (+ acc i))))]
    (loop n 0)))
```

- Because `defn` names never take a `^Type` annotation (only params and `let` bindings do), `^pure` and `^total` before a `defn` name are syntactically unambiguous in `src/parser.rs`.
- In `letrec`, `^pure` and `^total` are reserved modifier keywords when attached directly to a binding name (and cannot conflict with user types because primitive/built-in keywords are lowercase and user types are PascalCase by convention; `pure` and `total` are reserved effect modifier tags in `^pure` / `^total`).
- Specifying both `^pure` and `^total` on the same definition is a parse error (`^total` already strictly implies `^pure`).

### 3.2 AST & Typed IR Impact

```rust
// src/ast.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectAnnotation {
    Pure,
    Total,
}
```

- Add `pub effect: Option<EffectAnnotation>` to `Defn` and `LetRecBinding` in `src/ast.rs`, carried through to `TypedDefn` and `TypedLetRecBinding` in `src/typecheck/mod.rs`.
- `src/macro_expand.rs` preserves leading `^pure`/`^total` metadata tokens on `defn` and `letrec` forms during macro expansion and `wilo expand` pretty-printing.

---

## 4. Effect Inference & Checking Algorithm (`src/verify/effects.rs`)

### 4.1 Expression Rules

Given an environment `Γ` mapping each top-level `defn` and local `letrec`/`fn` binding to its inferred `Effect`:

- **Literals, `LocalVar`, `DefnRef`, `RecordCtor`/`VariantCtor` values, `Fn` value creation:** `PureTotal` (evaluating a lambda allocates a closure without executing its body; the body's effect is stored as the closure's *latent effect*).
- **Constructors (`Tuple`, `Array`, `RecordCtor`, `VariantCtor` calls), `FieldGet`, `As`, `Do`, `Let`:** Join of all subexpression effects.
- **`If cond then else`:** `eff(cond) ⊔ eff(then) ⊔ eff(else)`.
- **`Match scrutinee arms`:** `eff(scrutinee) ⊔ ⨆ eff(arm.body)`.
- **Direct call to `Builtin(b)`:** `builtin_effect(b, concrete_operand_ty) ⊔ ⨆ eff(arg)` (noting `Builtin::Div` is `PureTotal` at `F32`/`F64` and `PurePartial` at `I32`/`I64`; `Builtin::ArrayInit` additionally joins the callback's latent effect).
- **Direct call to top-level `Defn(f)` or `letrec` binding `g`:** `Γ(f) ⊔ ⨆ eff(arg)`.
- **Indirect call through closure expression `callee`:** `eff(callee) ⊔ latent_eff(callee) ⊔ ⨆ eff(arg)`.

### 4.2 Basic Closure Effect Tracking

Without adding effect variables to HM types, `src/verify/effects.rs` uses a simple, sound two-tier rule for closures:
1. **Known local closures:** When `callee` is an immediate `(fn ...)` literal, a `DefnRef`, a `BuiltinRef`, or a local `let`/`letrec` variable bound to one, its exact latent effect is tracked in `Γ`. This handles common idioms such as `(array-init n (fn [i] (* i 2)))` cleanly.
2. **Higher-order function parameters / escaped closures:** Any closure obtained from a function parameter, ADT/record field, array element, or `if`/`match` joining unknown functions defaults conservatively to latent effect **`Effectful`** unless the enclosing higher-order call site is directly inlined/known or future Phase 4 closure effect annotations (`^(pure-fn [...])`) are supplied.

### 4.3 SCC-Aware Propagation & Checking

1. Reuses the top-level call-graph Tarjan SCC decomposition (`src/typecheck/scc.rs`), processing SCCs in bottom-up topological order.
2. Within a single SCC (possibly mutually recursive):
   - Initialize every function in the SCC to `PureTotal` if non-recursive, or `PurePartial` if the SCC has a self-edge or size `> 1` (since unproved recursion may diverge).
   - Iterate effect inference over the SCC bodies until a fixed point is reached (bounded by at most 3 iterations per SCC because the lattice has height 2).
3. Validate annotations after fixpoint:
   - **`^pure`:** Requires inferred `eff <= PurePartial`. Rejects any `Effectful` call with a diagnostic pointing to the first offending expression span.
   - **`^total`:**
     - Always rejects `Effectful` calls as a hard compile error.
     - In `VerifyMode::Erased` / `CheckContracts`: permits `PurePartial` operations only when the function is non-recursive and either contains only `PureTotal` operations or is accompanied by contracts intended for `wilo verify` (emitting a warning or deferring trap-freedom checks to `wilo verify`, while rejecting direct `(unreachable)` without guard or `Effectful` calls immediately).
     - In `VerifyMode::Verify`: every `PurePartial` built-in inside a `^total` function generates a mandatory RFC-18 `SafetyTrapFree` obligation, and every recursive `^total` function generates a `Termination` obligation (Phase 3). A `^total` function verifies only when all of its safety and termination obligations are discharged.
4. **Specification contexts:** Inside `requires`, `ensures`, `invariant`, `defspec`, and `ghost`, `Effectful` is **always a hard compile error** regardless of mode.

---

## 5. End-to-End Example

```clojure
(defn ^total clamp-nonneg [^i64 x] -> i64
  (if (< x 0) 0 x))

(defn ^pure array-first-or-zero [^ (array i64) xs] -> i64
  (if (= (array-len xs) 0)
    0
    (array-get xs 0))) ;; PurePartial: allowed in ^pure (and verified trap-free in RFC-18)

;; Compile error (effects): `bad-pure` is annotated `^pure`,
;; but calls effectful built-in `println`
;; (defn ^pure bad-pure [^i64 x] -> i64
;;   (println "debug")
;;   x)

(defn main []
  (print-i64 (clamp-nonneg -5))
  (print-char \space)
  (print-i64 (array-first-or-zero (array 10 20)))
  (println ""))
```

---

## 6. Verification Strategy

1. **Built-in classification coverage (`src/verify/effects.rs` unit tests):**
   - Exhaustive `match` over `Builtin` (no wildcard `_`) so adding any future built-in forces an explicit effect classification at compile time.
   - Verify `Builtin::Div` classifies as `PureTotal` on `f32`/`f64` and `PurePartial` on `i32`/`i64`.
   - Verify all `bytes-builder-*`, `print-*`, `clock-ns`, and `fs--*` built-ins classify as `Effectful`.
2. **SCC & annotation diagnostic tests (`tests/verify_effects.rs`):**
   - Direct and transitive calls from `^pure` / `^total` into `Effectful` functions across single and mutually recursive SCCs are rejected with accurate spans.
   - Known local lambda passed to `array-init` inside `^pure` succeeds if body is pure and fails if body calls `println`.
   - Unannotated higher-order parameter invoked inside `^pure` is conservatively rejected as potentially `Effectful`.
   - Mutually recursive `letrec` with `^pure` propagates effects across sibling bindings.
3. **Erasure test:** Adding `^pure` and `^total` annotations to an existing program produces byte-for-byte identical `.wat` output.
