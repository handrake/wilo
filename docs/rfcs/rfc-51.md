# RFC-51: Translation Validation for Lowering and Monomorphization (`src/lower/`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-19 (`docs/rfcs/rfc-19.md`), RFC-20 (`docs/rfcs/rfc-20.md`), RFC-27 (`docs/rfcs/rfc-27.md`), RFC-36 (`docs/rfcs/rfc-36.md`)
- **Target:** Per-compilation translation validator (`src/verify/tv_lower.rs`, invoked via `wilo verify --validate-lower`) proving semantic preservation from `TypedProgram` to `LoweredModule`

---

## 1. Summary

Formal verification at the Wilo source level (Phases 1–5) proves that a `TypedProgram` satisfies its contracts, termination measures, and safety invariants. However, Wilo's lowering pass (`src/lower/`: `monomorphize.rs`, `closure.rs`, `registry.rs`) performs five nontrivial whole-program transformations before WAT emission:

1. Full monomorphization of polymorphic `defn`s, ADTs, records, tuples, arrays, and constrained built-ins with numeric defaulting.
2. Elision of zero-sized `unit` (`nil`) parameters, return values, struct fields, closure captures, and array elements.
3. Closure conversion into unboxed WasmGC subtype hierarchies (`$clo_N` / `$clo_sub_M`) with `letrec` mutable-nullable backpatching.
4. Tail-position preservation across `defn`/`fn` bodies, `let`/`letrec`/`do`, `if`, and `match` arms.
5. Interning of mutually recursive GC heap types into `LoweredModule` tables (`arrays`, `tuples`, `records`, `adts`, `closure_sigs`).

Subtle bugs in `src/lower/`—such as `docs/known-issues.md` **#001** (interning `(array Json)` before `Json` registered duplicate `$arr_0` and `$arr_1` types for the same element)—can silently break type soundness or miscompile verified source code. Rather than proving the entire Rust implementation of `src/lower/` once and for all (which would freeze compiler evolution), RFC-51 adopts **Translation Validation**: **`src/verify/tv_lower.rs`** independently checks each compilation's specific `(TypedProgram, LoweredModule)` pair under **`wilo verify --validate-lower`**, discharging structural invariants and equivalence VCs (optionally kernel-checked via RFC-48/RFC-49).

### Goals
- Validate every compilation of `TypedProgram -> LoweredModule` with zero external Rust crates (`std`-only).
- Check five concrete lowering invariants: monomorphic specialization, `unit` elision with side-effect ordering, closure capture lifting + `letrec` initialization, tail-call classification, and canonical recursive GC type interning.
- Catch real lowering bugs (including `#001`-class duplicate recursive array types, dropped side effects in `unit` positions, mismatched capture indices, or broken `field_map` projections) before WAT emission.
- Keep instrumentation of `src/lower/` minimal: emit a lightweight `LoweringWitness` map alongside `LoweredModule` without altering lowering logic.

### Non-Goals (Deferred to Future RFCs)
- Validating macro expansion (`src/macro_expand.rs`) or type inference (`src/typecheck/`).
- Validating WAT text emission (`src/emit_wat/`, covered in RFC-52).
- Validating optimization passes not yet present in `src/lower/`.

---

## 2. Simulation Relation & Lowering Witness

To compare `TypedProgram` against `LoweredModule` without re-running the lowerer, `src/lower/` records a read-only `LoweringWitness` side table when `--validate-lower` is active:

```rust
pub struct LoweringWitness {
    /// Maps each monomorphized FuncId -> its source (defn name or lambda span, concrete type args).
    pub func_origins: HashMap<FuncId, FuncOrigin>,
    /// Maps each ConcreteType -> canonical WasmValType (None for unit).
    pub type_erasure: HashMap<ConcreteType, Option<WasmValType>>,
    /// Maps each lowered local/capture -> original typed variable binding.
    pub var_maps: HashMap<FuncId, HashMap<TypedVarId, LoweredBinding>>,
}
```

### Value Correspondence (`~`)
`tv_lower.rs` defines a type-indexed simulation relation `v_src ~[T] v_low`:
- `Unit`: `nil ~[unit] ()` (zero Wasm values; observable side-effect trace must still match).
- Scalars: `i32`, `i64`, `f32`, `f64`, `bool` (`i32` `0`/`1`), `char` (`i32` scalar value) map identically.
- Compounds: a `TypedProgram` tuple/record/variant value `C(v_0, ..., v_{k-1})` relates to a lowered struct `S(w_0, ..., w_{m-1})` iff for every source field `i`:
  - if `T_i == unit`, `field_map[i] == None`;
  - otherwise `field_map[i] == Some(j)` and `v_i ~[T_i] w_j`.
- Closures: a source closure `(lam, env)` of type `(fn [A...] R)` relates to `(sub_id, func_id, caps)` of `ClosureSig(sid)` iff calling both on related non-unit arguments produces related results and identical observable I/O traces.

---

## 3. The Five Validated Lowering Invariants (`src/verify/tv_lower.rs`)

### 3.1 Monomorphic Specialization & Numeric Defaulting
For every `LoweredFunc` in `module.funcs`:
- Look up its `FuncOrigin` (`defn` or lifted `fn` + concrete substitution `sigma`).
- Independently apply `sigma` to the `TypedDefn`'s polymorphic scheme in `TypedProgram` and check that:
  1. Every remaining unconstrained `Int`/`Num` type variable defaulted to `i64`, and `Float` defaulted to `f64`.
  2. Every `BuiltinOp { builtin, operand_ty, .. }` satisfies `operand_ty`'s constraint (`Num`, `Int`, `Float`, `Ord`, `Eq`, `Hash`) and matches the monomorphized argument types.
  3. Parameter types `func.params` and return type `func.ret` equal the `unit`-filtered erasure of the specialized source signature.

### 3.2 Zero-Sized `unit` Elision & Side-Effect Order Preservation
Wilo elides `unit` values from parameters, returns, tuple/record/variant fields, closure captures, and `ArrayTarget::Unit` (`$arr_unit`). A classic compiler bug is dropping a `unit`-typed expression that performs I/O (`print-str`), traps (`assert`, division by zero, OOB), or mutates a `bytes-builder`.

`tv_lower.rs` traverses each `TypedExpr` in lockstep with its `LoweredExpr` and enforces:
1. **Evaluation order:** Every source subexpression—including `unit`-typed arguments to `CallDirect`, `CallClosure`, `MakeTuple`, `MakeRecord`, `MakeVariant`, `MakeArray`, `Let` bindings (`(None, expr)`), and `Do` prefixes—appears in the lowered IR in the **exact left-to-right source order** before the consuming operation executes.
2. **Projection soundness:** `TupleGet` / `RecordGet` with `wasm_field_idx == None` still evaluates `target` (preserving traps/effects) before yielding `LoweredExprKind::Unit`; `wasm_field_idx == Some(j)` matches `field_map[src_idx] == Some(j)`.
3. **Unit arrays:** For `(array unit)`, `tv_lower.rs` verifies `target == ArrayTarget::Unit`, element expressions are evaluated for effects, and `ArrayLen` / `ArrayHelperCall` preserve exact length/bounds checks.

### 3.3 Closure Capture Lifting & `letrec` Backpatching
For every `MakeClosure { subtype_id, func_id, captures }`, `LoadCapture`, and `LetRec { allocs, backpatches, body }`:
1. `func_id` is present in `module.declared_funcs` (required for WasmGC `(elem declare func ...)`).
2. `module.funcs[func_id].env` has `Some(ClosureEnvInfo { sig_id, subtype_id, .. })` matching `closure_subtypes[subtype_id].sig_id`.
3. Capture slot bijection: every free variable of the source lambda maps either to `ScopeBinding::Unit` (if `unit`) or to a unique capture field `0..fields.len()`, and every `LoadCapture { field_index, nullable, .. }` reads the exact field (offset by 1 for `$code`) with `nullable == fields[field_index - 1].mutable_nullable`.
4. **`letrec` backpatch safety:** Every `mutable_nullable` capture allocated with `NullRef` in `LetRec::allocs` is backpatched by `LetRec::backpatches` **before** any closure in the `letrec` group can be invoked, proving no `LoadCapture`'s `ref.as_non_null` can trap on an uninitialized self-reference.

### 3.4 Tail-Call Classification (`is_tail`)
`tv_lower.rs` independently computes the canonical tail-position predicate `is_tail(expr)` over the source `TypedExpr` (`defn`/`fn` body, last expression of `let`/`letrec`/`do`/`match` arm, both branches of `if`, and **never** inside non-final sequence elements or sub-arguments) and verifies that `LoweredExpr` preserves identical tail-call structure—ensuring no spurious wrapper `let` binding, `unit` trailing expression, or `Match` arm rewrite silently demotes a tail call to a non-tail call (which would break constant-stack tail recursion guarantees from RFC-19/RFC-36).

### 3.5 Canonical Recursive GC Type Interning (Catching `#001`)
`tv_lower.rs` checks a strict **injectivity & canonicality invariant** over all interned GC type tables in `LoweredModule`:
- **No duplicate array types:** For every pair `a != b` in `module.arrays`, `a.elem_wasm != b.elem_wasm`. Furthermore, for every `ConcreteType::Array(elem)` reachable in `TypedProgram`, every occurrence in `LoweredModule` (fields, params, locals, `MakeArray`, `ArrayHelperCall`) uses the **exact same `ArrayId`**.
- **No duplicate tuples, records, ADTs, or closure signatures:** `tuples`, `records`, `adts`, and `closure_sigs` contain no two distinct IDs with identical structural/nominal definitions, and all `field_map` lengths match source definitions.
- **No dangling IDs or cycles without indirection:** Every `ArrayId`, `TupleId`, `RecordId`, `AdtId`, `SigId`, `SubtypeId`, `StrLitId`, and `FuncId` is in bounds and well-sorted.

*Catching `docs/known-issues.md` #001:* Under the buggy pre-fix `intern_array_target`, `(let [xs (array (JInt 1)) doc (JArr xs)] nil)` produced `$arr_0` (`elem_wasm = AdtRef(0)`) inside `JArr` and `$arr_1` (`elem_wasm = AdtRef(0)`) at `MakeArray`. Rule 3.5 rejects this immediately with `DuplicateArrayType { first: ArrayId(0), second: ArrayId(1), elem: AdtRef(0) }`.

---

## 4. Bisimulation VC Generation & Kernel Integration

Beyond fast structural checks (`O(|LoweredModule|)`), for functions with non-trivial control flow (`match` pattern compilation, nested `letrec`, or arithmetic built-in desugaring), `tv_lower.rs` emits a per-function **equivalence VC** asserting:

```text
forall args_src ~ args_low.
  eval_typed(fn_src, args_src) ~ eval_lowered(fn_low, args_low)
```

These VCs reuse the RFC-20 SMT backend and, when `--kernel-check` is active, are replayed through `src/verify/kernel.rs` (RFC-48/RFC-49) and bundled into `.wilo.proof` (RFC-50) with `(validated-lower true)`.

---

## 5. Compiler Module Impacts

- **`src/verify/tv_lower.rs` (new):** Implements the five structural validators, `LoweringWitness` verification, and per-function equivalence VC generator.
- **`src/lower/` (`mod.rs`, `monomorphize.rs`, `closure.rs`, `registry.rs`):** Adds optional `lower_with_witness(program) -> Result<(LoweredModule, LoweringWitness), CompileError>` (zero overhead when `--validate-lower` is off).
- **`src/main.rs`:** Adds `--validate-lower` flag to `wilo verify` (and optional post-lowering check in `wilo build --validate-lower`).

---

## 6. End-to-End Example

```clojure
(deftype Json
  (JInt i64)
  (JArr (array Json)))

(defn count-ints [^Json j ^i64 acc] -> i64
  (match j
    [(JInt _) (+ acc 1)]
    [(JArr xs) (count-arr xs 0 (array-len xs) acc)]))

(defn count-arr [^(array Json) xs ^i64 i ^i64 n ^i64 acc] -> i64
  (if (>= i n)
    acc
    (count-arr xs (+ i 1) n (count-ints (array-get xs i) acc))))

(defn main []
  (let [xs (array (JInt 1) (JInt 2))
        doc (JArr xs)]
    (print-i64 (count-ints doc 0))))
```

Running:

```sh
wilo verify --validate-lower --kernel-check examples/json_count.wilo
```

1. Checks `module.arrays` has a single canonical `ArrayId(0)` for `(array Json)` referenced by both `JArr`'s variant payload and `(array (JInt 1) (JInt 2))`.
2. Checks `unit` return of `main` preserves `(print-i64 ...)` effect order.
3. Checks `count-arr`'s recursive self-call and `count-ints`'s call to `count-arr` remain in strict tail position.
4. Discharges per-function equivalence VCs and reports:
   ```text
   [OK] tv-lower: 3 funcs, 1 ADT, 1 array, 0 closures validated (2.3 ms)
   ```

---

## 7. Verification Strategy

1. **Fault-injection / mutation suite (`tests/verify_tv_lower.rs`):**
   - Construct valid `(TypedProgram, LoweredModule, LoweringWitness)` tuples and inject deliberate lowering bugs:
     - Duplicate recursive `ArrayId` (`#001` regression simulation).
     - Dropping a side-effecting `unit` argument in `MakeTuple` or `CallDirect`.
     - Swapping two closure capture indices or omitting a `declared_funcs` entry.
     - Leaving a `letrec` `mutable_nullable` capture un-backpatched.
     - Reordering a tail call behind a spurious non-unit drop or `unit` wrapper.
     - Wrong `field_map` index on a record with `unit` fields.
   - Verify `tv_lower.rs` rejects **every** injected fault with a pinpointed diagnostic.
2. **Corpus validation:**
   - Run `wilo verify --validate-lower` across all existing integration test programs in `tests/` and `examples/` (covering ADTs, closures, `letrec`, `Vec`, `OrdMap`, `HashMap`, `bytes`, `unit` arrays) and assert 100% pass rate with zero warnings.
