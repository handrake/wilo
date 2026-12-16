# RFC-5: Numeric Conversions, Wasm-Native Math, and Integer Bitwise Operations

- **Status:** Implemented
- **Date:** 2026-12-17
- **Depends on:** RFC-1 (`docs/rfcs/rfc-1.md`), RFC-3 (`docs/rfcs/rfc-3.md`)
- **Target:** WebAssembly core numeric/bitwise instructions in `.wat`, executed via `wasmtime`

---

## 1. Summary

RFC-5 completes Wilo's core primitive numeric instruction set by adding three groups of zero-overhead, Wasm-native built-in functions:

1. **Explicit numeric and character conversions** (`i32->i64`, `i32->i64-u`, `i64->i32`, `i32->f32`, `i32->f64`, `i64->f32`, `i64->f64`, `f32->f64`, `f64->f32`, `f32->i32`, `f32->i64`, `f64->i32`, `f64->i64`, `char->i32`, `i32->char`).
2. **Wasm-native math operations** (`sqrt`, `floor`, `ceil`, `trunc`, `nearest` over `Float`; `abs`, `min`, `max` over `Num`).
3. **Integer bitwise and bit-counting operations** (`bit-and`, `bit-or`, `bit-xor`, `bit-not`, `shl`, `shr-u`, `shr-s`, `rotl`, `rotr`, `clz`, `ctz`, `popcnt` over `Int`).

These primitives unlock floating-point scientific/physics benchmarks (`n-body`, `spectral-norm`, `mandel`), hashing and cryptography workloads (`xxh64`, `sha256`, `blake2b`), and pure-Wilo bit-level data structures (32-way persistent vectors and HAMT maps).

### Goals (Milestone 5)
- Explicit, type-safe numeric conversions with zero implicit coercion and saturating float-to-int truncation (`trunc_sat`).
- Validated Unicode scalar conversion for `i32->char` (trapping via `unreachable` on negative values, surrogates `0xD800..=0xDFFF`, or `> 0x10FFFF`), preserving Wilo's UTF-8 `char` invariant.
- Constrained polymorphic math built-ins (`Float` for `sqrt`/`floor`/`ceil`/`trunc`/`nearest`; `Num` for `abs`/`min`/`max`) lowered directly onto Wasm instructions or branchless `select` shims.
- Full set of constrained `Int` (`i32`/`i64`) bitwise, shift, rotate, and bit-counting built-ins lowered directly to single Wasm instructions.
- First-class closure wrapper support for every new built-in (consistent with RFC-1).
- Expanded `bench/tests/` coverage with real numeric and bitwise benchmarks (`n_body`, `spectral_norm`, `mandel`, `xxh64`).

### Non-Goals (Deferred to Future RFCs)
- Transcendental math (`sin`, `cos`, `tan`, `atan2`, `exp`, `log`, `pow`) — not native Wasm instructions; deferred to a future math library RFC.
- Unsigned integer primitive types (`u32`, `u64`) or unsigned division/comparison operators.
- Float-to-string / string-to-number formatting (`f64->str`, `str->i64`).
- SIMD (`v128`) vector intrinsics.

---

## 2. Built-in Surface & Semantics

All new names are registered in `Builtin` (`src/typecheck/builtin.rs`), cannot be redefined by top-level `defn`/`defmacro`/constructors, may be shadowed locally in `let`/`fn`/`letrec`/`match`, and work both as direct calls and as first-class function values.

### 2.1 Numeric & Character Conversions

| Built-in | Type | Wasm Lowering | Semantics |
| :--- | :--- | :--- | :--- |
| `i32->i64` | `(fn [i32] i64)` | `i64.extend_i32_s` | Sign-extending widening |
| `i32->i64-u` | `(fn [i32] i64)` | `i64.extend_i32_u` | Zero-extending widening (e.g. unsigned bytes from `str-byte-at`) |
| `i64->i32` | `(fn [i64] i32)` | `i32.wrap_i64` | Low 32 bits wrap |
| `i32->f32` | `(fn [i32] f32)` | `f32.convert_i32_s` | Signed int to IEEE 754 `f32` |
| `i32->f64` | `(fn [i32] f64)` | `f64.convert_i32_s` | Signed int to IEEE 754 `f64` |
| `i64->f32` | `(fn [i64] f32)` | `f32.convert_i64_s` | Signed int to IEEE 754 `f32` |
| `i64->f64` | `(fn [i64] f64)` | `f64.convert_i64_s` | Signed int to IEEE 754 `f64` |
| `f32->f64` | `(fn [f32] f64)` | `f64.promote_f32` | Exact widening |
| `f64->f32` | `(fn [f64] f32)` | `f32.demote_f64` | Round-to-nearest-even narrowing |
| `f32->i32` | `(fn [f32] i32)` | `i32.trunc_sat_f32_s` | Saturating truncation (`NaN` -> `0`, clamps on overflow) |
| `f32->i64` | `(fn [f32] i64)` | `i64.trunc_sat_f32_s` | Saturating truncation |
| `f64->i32` | `(fn [f64] i32)` | `i32.trunc_sat_f64_s` | Saturating truncation |
| `f64->i64` | `(fn [f64] i64)` | `i64.trunc_sat_f64_s` | Saturating truncation |
| `char->i32` | `(fn [char] i32)` | *(no-op)* | Extracts Unicode scalar value |
| `i32->char` | `(fn [i32] char)` | `call $i32_to_char` | Traps via `unreachable` unless `0 <= c <= 0x10FFFF` and not `0xD800..=0xDFFF` |

### 2.2 Wasm-Native Math Operations

| Built-in | Polymorphic Scheme | `i32` / `i64` Lowering | `f32` / `f64` Lowering |
| :--- | :--- | :--- | :--- |
| `sqrt` | `forall a: Float. (fn [a] a)` | *(type error)* | `f32.sqrt` / `f64.sqrt` |
| `floor` | `forall a: Float. (fn [a] a)` | *(type error)* | `f32.floor` / `f64.floor` |
| `ceil` | `forall a: Float. (fn [a] a)` | *(type error)* | `f32.ceil` / `f64.ceil` |
| `trunc` | `forall a: Float. (fn [a] a)` | *(type error)* | `f32.trunc` / `f64.trunc` |
| `nearest` | `forall a: Float. (fn [a] a)` | *(type error)* | `f32.nearest` / `f64.nearest` |
| `abs` | `forall a: Num. (fn [a] a)` | `call $i32_abs` / `call $i64_abs` | `f32.abs` / `f64.abs` |
| `min` | `forall a: Num. (fn [a a] a)` | `call $i32_min` / `call $i64_min` | `f32.min` / `f64.min` |
| `max` | `forall a: Num. (fn [a a] a)` | `call $i32_max` / `call $i64_max` | `f32.max` / `f64.max` |

- Integer `abs` wraps on `MIN` (`i32::MIN` / `i64::MIN`) via two's complement `0 - x`, matching Wasm integer arithmetic semantics.
- Float `min` / `max` follow IEEE 754 Wasm semantics (`f32.min`/`f64.min` propagate `NaN`).
- When called in tail position, integer shims (`$i32_abs`, `$i64_abs`, `$i32_min`, `$i32_max`, `$i64_min`, `$i64_max`, `$i32_to_char`) emit `return_call`.

### 2.3 Integer Bitwise & Bit-Counting Operations

All bitwise built-ins carry `Constraint::INT` (satisfied by `i32` and `i64`, defaulting to `i64` when unconstrained):

| Built-in | Polymorphic Scheme | `i32` Lowering | `i64` Lowering |
| :--- | :--- | :--- | :--- |
| `bit-and` | `forall a: Int. (fn [a a] a)` | `i32.and` | `i64.and` |
| `bit-or` | `forall a: Int. (fn [a a] a)` | `i32.or` | `i64.or` |
| `bit-xor` | `forall a: Int. (fn [a a] a)` | `i32.xor` | `i64.xor` |
| `bit-not` | `forall a: Int. (fn [a] a)` | `i32.const -1; i32.xor` | `i64.const -1; i64.xor` |
| `shl` | `forall a: Int. (fn [a a] a)` | `i32.shl` | `i64.shl` |
| `shr-u` | `forall a: Int. (fn [a a] a)` | `i32.shr_u` | `i64.shr_u` |
| `shr-s` | `forall a: Int. (fn [a a] a)` | `i32.shr_s` | `i64.shr_s` |
| `rotl` | `forall a: Int. (fn [a a] a)` | `i32.rotl` | `i64.rotl` |
| `rotr` | `forall a: Int. (fn [a a] a)` | `i32.rotr` | `i64.rotr` |
| `clz` | `forall a: Int. (fn [a] a)` | `i32.clz` | `i64.clz` |
| `ctz` | `forall a: Int. (fn [a] a)` | `i32.ctz` | `i64.ctz` |
| `popcnt` | `forall a: Int. (fn [a] a)` | `i32.popcnt` | `i64.popcnt` |

Shift and rotate counts follow standard Wasm semantics (masked modulo 32 for `i32` and modulo 64 for `i64`).

---

## 3. Compiler Changes

Because `src/lower/monomorphize.rs` handles all non-array `Builtin` variants generically via `LoweredExprKind::BuiltinOp`, RFC-5 requires changes in only three places:

1. **`src/typecheck/builtin.rs`:** Add the new `Builtin` variants, name mappings, and constrained polymorphic / monomorphic schemes.
2. **`src/emit_wat/wat/runtime_shims.wat`:** Add compact branchless `select` shims for `$i32_abs`, `$i64_abs`, `$i32_min`, `$i32_max`, `$i64_min`, `$i64_max`, and the Unicode scalar validator `$i32_to_char`.
3. **`src/emit_wat/expr.rs`:** Emit the corresponding Wasm instructions and shim calls inside `emit_builtin`.

---

## 4. End-to-End Example

```clojure
(defn hypotenuse [^i64 a ^i64 b] -> f64
  (let [fa (i64->f64 a)
        fb (i64->f64 b)]
    (sqrt (+ (* fa fa) (* fb fb)))))

(defn mix64 [^i64 x] -> i64
  (let [y (bit-xor x (shr-u x 33))]
    (rotl (bit-and y 255) 4)))

(defn main []
  (assert (= (f64->i64 (hypotenuse 3 4)) 5))
  (assert (= (popcnt 255) 8))
  (assert (= (char->i32 (i32->char 65i32)) 65i32))
  (assert (= (abs (- 42)) 42))
  (assert (= (min 3.5 1.25) 1.25))
  (assert (>= (mix64 123456789) 0))
  (println "RFC5_OK"))
```

---

## 5. Verification Strategy

1. **Integration & Wasmtime execution tests (`tests/core.rs`, `tests/diagnostics.rs`):**
   - All 15 numeric/char conversions (including signed vs. unsigned `i32->i64` vs. `i32->i64-u`, saturating `f64->i64` on `NaN`/`Inf`/large floats, `char->i32`, and valid + trapping `i32->char` on negative, surrogate `0xD800`, and `0x110000`).
   - All float math built-ins (`sqrt`, `floor`, `ceil`, `trunc`, `nearest`, `abs`, `min`, `max`) across both `f32` and `f64`, plus `abs`/`min`/`max` across `i32` and `i64`.
   - All 12 bitwise & bit-counting built-ins across both `i32` and `i64` (including arithmetic `shr-s` vs. logical `shr-u` on negative values, `rotl`/`rotr` round-trips, `bit-not`, `clz`/`ctz`/`popcnt`).
   - First-class closure wrappers and tail calls (`return_call`) for new built-ins.
   - Type error rejections (`sqrt` on `i64`, `bit-and` on `f64`, `i64->f64` on `i32`, redefinition of new built-ins).
2. **New benchmarks (`bench/tests/`):**
   - `bench/tests/n_body.wilo`, `bench/tests/spectral_norm.wilo`, `bench/tests/mandel.wilo`, and `bench/tests/xxh64.wilo`, all verified via `python3 bench/bench.py --smoke`.
