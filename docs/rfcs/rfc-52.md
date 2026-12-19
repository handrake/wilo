# RFC-52: Translation Validation for WasmGC WAT Emission (`src/emit_wat/`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-18 (`docs/rfcs/rfc-18.md`), RFC-21 (`docs/rfcs/rfc-21.md`), RFC-22 (`docs/rfcs/rfc-22.md`), RFC-23 (`docs/rfcs/rfc-23.md`), RFC-51 (`docs/rfcs/rfc-51.md`)
- **Target:** Per-compilation translation validator (`src/verify/tv_wat.rs`, invoked via `wilo verify --validate-wat`) lifting emitted `.wat` into a formal WasmGC + `tail-call` operational model and proving equivalence to `LoweredModule`

---

## 1. Summary

RFC-51 validates lowering from `TypedProgram` to `LoweredModule`. One final compilation phase remains between verified source semantics and the artifact executed by `wasmtime`: **`src/emit_wat/`** (`mod.rs`, `types.rs`, `expr.rs`, `runtime.rs`), which formats `LoweredModule` directly into WebAssembly Text Format (`.wat`) using WasmGC (`struct.*`, `array.*`, `ref.cast`, `br_on_cast`, `ref.as_non_null`, unified `(rec ...)`) and the `tail-call` proposal (`return_call`, `return_call_ref`).

Because Wilo emits `.wat` as plain text directly from `LoweredModule` (without an external assembler crate), codegen bugs—such as emitting `call` instead of `return_call` in tail position, omitting `(type $fn_N)` on a closure body, forgetting `ref.as_non_null` on a nullable local, swapping `struct.get` field names, or miscompiling nested `match` `br_on_cast` blocks—could invalidate source-level proofs or trigger runtime traps.

RFC-52 introduces **`src/verify/tv_wat.rs`**, invoked via **`wilo verify --validate-wat`**. It parses the actual emitted `.wat` text back using Wilo's `std`-only S-expression reader (`src/sexpr.rs`), lifts each WAT function body into a formal **WasmGC + `tail-call` operational model** (stack-to-SSA IR), and discharges equivalence VCs against `LoweredModule`. Combined with RFC-51 (`--validate-lower`), this establishes an end-to-end verified compilation chain from Wilo source all the way to the `.wat` artifact executed by `wasmtime`.

### Goals
- Parse and validate the **exact emitted `.wat` text** (`emit_wat(&module)`) rather than an intermediate AST, ensuring no formatting or string-interpolation bug escapes validation.
- Model Wilo's full WasmGC + `tail-call` instruction subset (`struct.new`, `struct.get`, `struct.set`, `array.new_fixed`, `array.new_default`, `array.new_data`, `array.len`, `array.get_u`/`array.get`, `array.set`, `array.copy`, `ref.cast`, `br_on_cast`, `ref.as_non_null`, `ref.eq`, `return_call`, `return_call_ref`, unified `(rec ...)` subtyping).
- Verify all WasmGC iso-recursive invariants mandated by `AGENTS.md`: unified `(rec ...)` supertype-before-subtype ordering, explicit `(type $fn_N)` on every closure body, complete `(elem declare func ...)`, and `(ref null $...)` + `ref.as_non_null` local discipline.
- Prove per-function semantic equivalence (values, traps, heap updates, I/O effects, and tail-call preservation) between each `LoweredFunc` and its lifted WAT function `$f{id}_{name}`.
- Remain 100% `std`-only (zero external Wasm parser crates).

### Non-Goals (Deferred to Future RFCs)
- Validating the `wasmtime` JIT / Cranelift / WasmGC runtime engine itself.
- Verifying hand-written WAT runtime shims under `src/emit_wat/wat/*.wat` (covered specifically in RFC-53).
- Parsing arbitrary third-party WAT features unused by Wilo (SIMD `v128`, exceptions, threads, multi-memory).

---

## 2. `.wat` S-Expression Lifting & Stack-to-SSA Reconstruction

Wilo's emitted `.wat` uses structured, deterministic S-expression syntax (folded and linear instructions inside `(module ...)`). `src/verify/tv_wat.rs` parses the `.wat` string with `src/sexpr.rs` into a typed `WatModule`:

```rust
pub struct WatModule {
    pub rec_types: Vec<WatTypeDef>,          // Unified (rec ...) definitions in order
    pub imports: Vec<WatImport>,             // WASI fd_write, clock_time_get
    pub globals: Vec<WatGlobal>,             // $g_str_N globals
    pub declared_funcs: HashSet<String>,     // (elem declare func ...)
    pub funcs: HashMap<String, WatFunc>,     // $f{id}_{name} and runtime helpers
    pub start_body: Vec<WatInstr>,           // (func (export "_start") ...)
    pub data_segments: HashMap<String, Vec<u8>>, // (data $str_lit_N "...")
}
```

### Symbolic Stack-to-SSA Lifting
For each emitted function `$f{id}_{name}`, `tv_wat.rs` runs a deterministic **abstract Wasm stack machine** over its instruction stream:
- Maintains a typed operand stack `Vec<(SsaId, WatValType)>`, a local environment `HashMap<String, (SsaId, WatValType)>`, and a structured label stack for `block`, `loop`, and `if`/`else`.
- Validates exact Wasm operand stack discipline (stack height, exact WasmGC reference nullability, and branch target arities) at every instruction—catching Wasm validation errors independently of `wasmtime`.
- Converts stack pushes/pops into an explicit **WasmGC SSA CFG** (`WatCfg`) where every instruction carries its exact operational precondition (e.g., trap on null for `ref.as_non_null`, trap on subtype mismatch for `ref.cast`, trap on `divisor == 0 || (a == MIN && b == -1)` for `i64.div_s`).

---

## 3. Formal WasmGC + `tail-call` Operational Model

`tv_wat.rs` checks both **structural module invariants** and **per-instruction operational semantics**:

### 3.1 Unified `(rec ...)` & Module-Level Invariants
1. **Single `(rec ...)` group & ordering:** Every `ClosureSig` (`$clo_N`, `$fn_N`), `$str`, `$bytes`, `$bytes_builder`, `$arr_N`, `$arr_unit`, `$tup_N`, `$rec_N`, `$adt_N`, `$adt_N_vV`, and `$clo_sub_M` from `LoweredModule` appears in the single `(rec ...)` group with every supertype (`$clo_N`, `$adt_N`) declared strictly before its `sub final` subtypes (`$clo_sub_M`, `$adt_N_vV`).
2. **Iso-recursive closure typing:** Every closure body function (`func.env.is_some()`) explicitly declares `(type $fn_{sid})` in its WAT header and is listed in `(elem declare func ...)`.
3. **String literal initialization (`_start`):** Every `StrLitId(idx)` in `LoweredModule::string_literals` has a matching `(global $g_str_{idx} ...)`, matching `(data $str_lit_{idx} "...")` with byte-exact content, and an `(array.new_data $str $str_lit_{idx} 0 len)` initializer in `_start` executed *before* `call $f{main}_{name}`.

### 3.2 Instruction Semantics Table

| WasmGC / Tail-Call Instruction | Formal Model in `tv_wat.rs` |
| :--- | :--- |
| `struct.new $T (v_0 ...)` | Allocates fresh GC object `r` of exact concrete type `$T` with fields `(v_0, ...)`; non-null. |
| `struct.get $T $f (r)` | Requires non-null `r : (ref $T)`; returns immutable/current field `$f` of heap object `r`. |
| `struct.set $T $f (r, v)` | Updates mutable field `$f` of `r` (used for `letrec` capture backpatching and `$bytes_builder`). |
| `array.new_fixed $arr_N k (v...)` | Allocates fresh array of length `k` with `arr[i] = v_i` for `0 <= i < k`. |
| `array.get` / `array.get_u` / `array.set` | Traps if `idx >=_u array.len(a)`; otherwise reads/writes element (zero-extended for `i8`). |
| `ref.cast (ref $Sub) (r)` | Traps iff dynamic type of `r` is not `<: $Sub`; otherwise narrows type to `(ref $Sub)`. |
| `br_on_cast $L (ref $Base) (ref $Sub)` | Branches to `$L` with narrowed `(ref $Sub)` iff dynamic type `<: $Sub`; else falls through with `(ref $Base)`. |
| `ref.as_non_null (r)` | Traps iff `r == null`; otherwise returns non-null `r`. Verified never to trap on Wilo locals initialized before read. |
| `return_call $f` / `return_call_ref $fn_N` | Tail-call transition: verifies instruction appears strictly in tail position (empty stack beneath args, matching return signature) and transfers control without growing the call stack. |

---

## 4. Equivalence VC Generation against `LoweredModule`

For each `LoweredFunc` (`$f{id}_{name}`), `tv_wat.rs` aligns the `LoweredExpr` tree with the lifted `WatCfg`:
1. **Expression & Control-Flow Lockstep:** Matches `If`, `Let`, `LetRec`, `Do`, `Match` (`block` + `br_on_cast` / equality checks), `MakeTuple`/`MakeRecord`/`MakeVariant`/`MakeClosure`, and `BuiltinOp` (`i32`/`i64` two's-complement bitvector ops from RFC-21, `$str_*`/`$bytes_*`/`$arr_*` helper calls).
2. **Tail-Call Equivalence:** Checks that every `CallDirect`, `CallClosure`, and tail-eligible `BuiltinOp` in tail position of `LoweredFunc` lowered to `return_call` or `return_call_ref $fn_N` (never a non-tail `call` followed by implicit return!).
3. **Trap & Effect Equivalence:** Emits a per-function equivalence VC (using `BV32`/`BV64` + functional heap arrays + ADT tags from RFC-21/RFC-22) proving that for all well-typed inputs and initial heap states, the lifted WAT CFG and `LoweredFunc` produce:
   - identical trap conditions (`trap_low(s) <=> trap_wat(s)`),
   - identical sequence of external/helper calls (`$print_*`, `$clock_ns`, `$bytes_builder_*`), and
   - identical return value (`ret_low(s) == ret_wat(s)`).
4. **Kernel & Certificate Integration:** Under `--validate-wat --kernel-check`, every WAT equivalence VC is reconstructed through `src/verify/alethe.rs` + `src/verify/kernel.rs` and recorded in `.wilo.proof` with `(validated-wat true)` (RFC-50).

---

## 5. Compiler Module Impacts

- **`src/verify/tv_wat.rs` (new):** WAT S-expression parser (reusing `src/sexpr.rs`), stack-to-SSA lifter, `(rec ...)` / iso-recursive type checker, WasmGC + `tail-call` operational semantics, and equivalence VC generator.
- **`src/main.rs`:** Adds `--validate-wat` flag to `wilo verify` (composing seamlessly with `--validate-lower`, `--kernel-check`, and `--emit-proof <path>`).

---

## 6. End-to-End Example

Consider a tail-recursive sum over an ADT `IntList` compiled by Wilo:

```clojure
(deftype IntList
  (Nil)
  (Cons i64 IntList))

(defn sum-list [^IntList xs ^i64 acc] -> i64
  (match xs
    [(Nil) acc]
    [(Cons h t) (sum-list t (+ acc h))]))
```

`src/emit_wat/` emits (excerpt):

```wat
(func $f1_sum_list (param $l0 (ref $adt_0)) (param $l1 i64) (result i64)
  (local $l2 (ref null $adt_0_v1))
  (local $l3 i64)
  (local $l4 (ref null $adt_0))
  (block $m_done (result i64)
    (block $arm0 (result (ref $adt_0))
      (br_on_cast $arm0 (ref $adt_0) (ref $adt_0_v0) (local.get $l0))
      (drop)
      (br $m_done (local.get $l1)))
    ...
    (local.set $l4 (struct.get $adt_0_v1 $f1 (ref.as_non_null (local.get $l2))))
    (return_call $f1_sum_list
      (ref.as_non_null (local.get $l4))
      (i64.add (local.get $l1) (local.get $l3)))))
```

Running:

```sh
wilo verify --validate-lower --validate-wat --kernel-check examples/sum_list.wilo
```

1. `tv_wat.rs` parses the `.wat`, confirms `$adt_0` precedes `$adt_0_v0`/`$adt_0_v1` in `(rec ...)`, lifts `br_on_cast` and `struct.get $adt_0_v1 $f0/$f1` into SSA, verifies `ref.as_non_null` cannot trap because `$l2`/`$l4` are assigned directly from the narrowed cast and non-null field, and confirms `return_call $f1_sum_list` is a true tail call.
2. Reports:
   ```text
   [OK] tv-wat: 2 funcs, 1 rec-group (3 types), 100% tail-calls preserved, 2 VCs kernel-checked (4.8 ms)
   ```

---

## 7. Verification Strategy

1. **WAT fault-injection / mutation suite (`tests/verify_tv_wat.rs`):**
   - Take valid `.wat` emitted by `emit_wat(&module)` and inject targeted codegen corruptions:
     - Replace `return_call` with `call` (tail-call regression).
     - Remove `(type $fn_0)` from a closure body or omit a function from `(elem declare func ...)`.
     - Swap `$f0` and `$f1` in `struct.get $adt_0_v1`.
     - Drop a `ref.as_non_null` before `struct.get` or reorder a subtype ahead of its supertype in `(rec ...)`.
     - Corrupt a byte in `(data $str_lit_0 "...")`.
   - Assert `tv_wat.rs` rejects **every** mutation with a clear diagnostic referencing the WAT function and instruction.
2. **Full corpus validation:**
   - Run `wilo verify --validate-wat` over all programs in `tests/` and `examples/`, and cross-check every validated `.wat` runs cleanly under `wasmtime run -W gc=y,function-references=y,tail-call=y`.
