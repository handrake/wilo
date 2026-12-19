# RFC-21: SMT Theories for Primitives, Fixed-Width Arithmetic, Bitvectors, and IEEE-754 Floats

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-5 (`docs/rfcs/rfc-5.md`), RFC-18 (`docs/rfcs/rfc-18.md`), RFC-20 (`docs/rfcs/rfc-20.md`)
- **Target:** Exact, sound SMT-LIB2 primitive theory encodings (`src/verify/smt/theories.rs`) covering `i32`/`i64`, RFC-5 bitwise ops, `bool`, `char`, `unit`, spec `int`, and `f32`/`f64`

---

## 1. Summary

Wilo's runtime executes on WebAssembly (`i32`, `i64`, `f32`, `f64`), where integers have exact 32-bit and 64-bit two's-complement semantics (RFC-5 adds bitwise ops, shifts, `popcnt`, `clz`, `ctz`, and explicit narrowing/widening conversions) and floats obey IEEE-754 binary32/binary64. At the same time, Wilo's specification language (RFC-16) provides unbounded mathematical `int` for ghost arithmetic, array lengths, and induction measures.

Encoding every `i64` purely as `(_ BitVec 64)` makes simple array indexing and linear arithmetic proofs (`0 <= i < len`, `lo + (hi - lo) / 2`) dramatically slower in SMT solvers, whereas encoding everything purely as unbounded `Int` cannot reason accurately about `(bit-and x 31)`, `(shr-u h shift)`, or `(popcnt bitmap)` in `std/hashmap.wilo` (RFC-11).

RFC-21 defines `src/verify/smt/theories.rs` with a **hybrid dual encoding**:
1. **Default range-bounded `Int` mode (`LIA`/`NIA`)** for arithmetic and indexing on `i32`/`i64`, with explicit range invariants (`[-2^31, 2^31 - 1]` / `[-2^63, 2^63 - 1]`) and two's-complement wrap/overflow semantics matching WebAssembly.
2. **Exact `(_ BitVec 32)` / `(_ BitVec 64)` encoding** automatically activated for terms involving RFC-5 bitwise operations (`bit-and`, `bit-or`, `bit-xor`, `bit-not`, `shl`, `shr`, `shr-u`, `popcnt`, `clz`, `ctz`), bridged cleanly with `Int` via signed/unsigned conversion axioms (`bv2int`/`int2bv`), or forced globally via `--int-mode bv`.
3. **Exact primitive sorts** for `bool`, `char` (Unicode scalar values), `unit` (singleton sort), spec `int` (`Int`), and IEEE-754 `f32`/`f64` with `--fp-mode exact|abstract`.

### Goals
- Preserve exact WebAssembly semantics (truncating division toward zero, shift-count masking `shift & 31` / `shift & 63`, signed vs unsigned conversions, IEEE-754 `NaN`/signed-zero rules).
- Keep linear arithmetic and array-index VCs fast in `LIA` without bit-blasting overhead.
- Verify bit-manipulation algorithms (such as HAMT bitmap indexing in `std/hashmap.wilo` and endian framing in `bytes`) with exact bitvector precision.
- Provide `--fp-mode abstract` as a fast sound over-approximation when exact IEEE-754 bit-blasting is unnecessary.

### Non-Goals
- Arbitrary-width bitvectors (`u8`, `u16`, `i128`) outside Wilo's type system.
- Automated real-number transcendental analysis (`sin`, `cos`, `exp`).

---

## 2. Primitive Sort Mapping

| Wilo Type | SMT Sort (Default) | Domain Invariant / Representation |
| :--- | :--- | :--- |
| `bool` | `Bool` | Built-in SMT `Bool` (`true`, `false`) |
| `int` (spec-only) | `Int` | Unbounded mathematical integer |
| `i32` | `Int` (or `(_ BitVec 32)`) | `(-2147483648 <= x <= 2147483647)` |
| `i64` | `Int` (or `(_ BitVec 64)`) | `(-9223372036854775808 <= x <= 9223372036854775807)` |
| `char` | `Int` | `(0 <= c <= 55295) || (57344 <= c <= 1114111)` (Unicode scalar value; excludes surrogates `0xD800..=0xDFFF`) |
| `unit` | `WiloUnit` | `(declare-datatypes ((WiloUnit 0)) (((wilo_nil))))` (singleton sort) |
| `f32` (`exact`) | `(_ FloatingPoint 8 24)` | IEEE-754 binary32 (`Float32`) |
| `f64` (`exact`) | `(_ FloatingPoint 11 53)` | IEEE-754 binary64 (`Float64`) |
| `f32` / `f64` (`abstract`) | Uninterpreted `WiloF32` / `WiloF64` | Sound uninterpreted operations + basic order axioms |

*Why singleton `WiloUnit` instead of erasing `unit` in SMT?* Unlike WasmGC codegen (which elides `unit`), keeping a 0-arity datatype `WiloUnit` with single constructor `wilo_nil` avoids special-casing polymorphic instantiations (`(Option unit)`, `(tuple i64 unit)`, `(array unit)`) while remaining trivial for SMT solvers (`(forall ((x WiloUnit)) (= x wilo_nil))`).

---

## 3. Fixed-Width Integers (`i32`, `i64`) and Bitvectors

### 3.1 Arithmetic & Truncating Division

WebAssembly's `i32.div_s` / `i64.div_s` and `rem_s` **truncate toward zero**, whereas SMT-LIB2's built-in `div` / `mod` use **Euclidean division** (non-negative remainder). `src/verify/smt/theories.rs` emits exact truncating helpers:

```smt2
(define-fun wilo_tdiv ((a Int) (b Int)) Int
  (ite (>= a 0)
    (ite (> b 0) (div a b) (- (div a (- b))))
    (ite (> b 0) (- (div (- a) b)) (div (- a) (- b)))))

(define-fun wilo_trem ((a Int) (b Int)) Int
  (- a (* b (wilo_tdiv a b))))
```

Wrapping arithmetic (when not proven overflow-free, or for explicit wrapping primitives) is modeled via `wilo_wrap_i32` / `wilo_wrap_i64`:

```smt2
(define-fun wilo_wrap_i32 ((x Int)) Int
  (- (mod (+ x 2147483648) 4294967296) 2147483648))

(define-fun wilo_wrap_i64 ((x Int)) Int
  (- (mod (+ x 9223372036854775808) 18446744073709551616) 9223372036854775808))
```

When RFC-18 overflow checking is active, `(+ a b)` emits `VcKind::IntOverflow` (`MIN <= a + b <= MAX`), after which `wilo_wrap_*` simplifies to plain `(+ a b)` in `LIA`—eliminating `mod` completely on the happy path.

### 3.2 Hybrid Bitvector Bridge for RFC-5 Bitwise Operations

Whenever a VC uses any RFC-5 bitwise operation (`bit-and`, `bit-or`, `bit-xor`, `bit-not`, `shl`, `shr`, `shr-u`, `popcnt`, `clz`, `ctz`), `theories.rs` chooses between:
- **Pure BV sub-fragment (`--int-mode bv` or automatic detection):** If the entire VC uses only fixed-width ints (no unbounded `int` or array lengths mixed with bitwise ops), lower `i32`/`i64` directly to `(_ BitVec 32)` / `(_ BitVec 64)` for maximum bit-blasting performance.
- **Hybrid Int↔BV bridge (`--int-mode hybrid`, default):** Keep `i32`/`i64` as `Int` at the VC boundary and bridge bitwise subterms via signed `wilo_i64_to_bv` / `wilo_bv_to_i64` (implemented using SMT-LIB2 `(_ int2bv 64)` and `bv2nat` with sign adjustment):

```smt2
(define-fun wilo_i32_to_bv ((x Int)) (_ BitVec 32)
  ((_ int2bv 32) (mod x 4294967296)))

(define-fun wilo_bv32_to_i32 ((b (_ BitVec 32))) Int
  (let ((u (bv2nat b)))
    (ite (>= u 2147483648) (- u 4294967296) u)))
```

Exact WebAssembly semantics for RFC-5 operations in BV:
- **`bit-and`, `bit-or`, `bit-xor`, `bit-not`:** `bvand`, `bvor`, `bvxor`, `bvnot`.
- **`shl`, `shr`, `shr-u`:** Mask shift count by `31` (`#x0000001f`) for `i32` or `63` (`#x000000000000003f`) for `i64`, then apply `bvshl`, `bvashr`, `bvlshr`.
- **`popcnt`:** Exact parallel bit-sum helper (6 lines of `bvadd` + `bvand` + `bvlshr` matching SWAR popcount), guaranteeing `0 <= popcnt(x) <= 32` (or `64`) and exact bit-level agreement with `i32.popcnt`/`i64.popcnt`.
- **`clz` / `ctz`:** Exact binary-search / `ite` bit-prefix helpers matching `i32.clz`/`i64.clz` and `i32.ctz`/`i64.ctz` (returning `32`/`64` for `0`).
- **Conversions:** `i32->i64` (identity on `Int`), `i32->i64-u` (`(ite (< x 0) (+ x 4294967296) x)`), `i64->i32` (`wilo_wrap_i32`), `char->i32` (identity on `Int`), `i32->char` (with `VcKind::Assert` checking valid Unicode scalar range).

---

## 4. Floating-Point Semantics (`f32`, `f64`)

Wilo supports two configurable float modes via `--fp-mode`:

### 4.1 `--fp-mode exact` (Default when floats appear in contracts)
Uses SMT-LIB2 `FloatingPoint` theory (`Float32`, `Float64`) with round-nearest-ties-to-even (`RNE`):
- Arithmetic: `fp.add RNE`, `fp.sub RNE`, `fp.mul RNE`, `fp.div RNE`, `fp.neg`, `fp.abs`, `fp.sqrt RNE`.
- Comparisons: `fp.eq`, `fp.lt`, `fp.leq`, `fp.gt`, `fp.geq` — faithfully modeling that `(= NaN NaN)` is `false` and `(= -0.0 +0.0)` is `true` in WebAssembly!
- Conversions: `((_ to_fp 8 24) RNE ...)`, `((_ to_fp 11 53) RNE ...)`, `fp.to_sbv` (with `VcKind::IntOverflow` guard checking non-NaN and in-bounds range, matching Wasm `i64.trunc_f64_s` trapping behavior).

### 4.2 `--fp-mode abstract`
Models `f32`/`f64` as uninterpreted sorts `WiloF32`/`WiloF64` with uninterpreted arithmetic functions and a `wilo_f64_is_nan` predicate. This is **sound** (any proof valid under abstract floats holds for IEEE-754 floats) and prevents solver timeouts when verifying data structures that merely store or pass floats without reasoning about rounding error.

---

## 5. Alternatives Considered & Compiler Module Impacts

### 5.1 Alternatives Considered
1. **Bitvectors everywhere (`(_ BitVec 32)` / `(_ BitVec 64)` for all integers):**
   - Eliminates `Int`↔`BV` bridging, but forces SMT solvers to bit-blast linear arithmetic and array-index expressions (`0 <= i && i < len`, `lo + (hi - lo) / 2`), degrading proof times by 10x–100x on array-heavy functions and complicating interaction with unbounded spec `int`.
2. **Pure uninterpreted bitwise functions in `LIA`:**
   - Fast for non-bitwise code, but cannot verify HAMT bitmap math (`popcnt`, `shl`, `bit-and`) in `std/hashmap.wilo` without brittle manual lemmas. The hybrid bridge + automatic BV mode gives exact bit-level proofs where needed and fast `LIA` everywhere else.
3. **Real arithmetic (`Real`) for floats:**
   - Unsound with respect to IEEE-754 rounding, overflow to `±Infinity`, signed zero, and `NaN` comparisons. Exact `FloatingPoint` theory (with sound `--fp-mode abstract` fallback) preserves soundness at all times.

### 5.2 Compiler Module Impacts
- `src/verify/smt/theories.rs`: Defines `IntEncodingMode` (`Hybrid`, `BitVec`), `FpEncodingMode` (`Exact`, `Abstract`), primitive sort selection, lazy helper emission (`wilo_tdiv`, `wilo_trem`, `wilo_wrap_i32`/`i64`, `wilo_popcnt_bv*`, `wilo_clz_bv*`, `wilo_ctz_bv*`), and `Int`↔`BV` bridge definitions.
- `src/main.rs`: Adds `--int-mode <hybrid|bv>` and `--fp-mode <exact|abstract>` options to `wilo verify`.

---

## 6. End-to-End Example

Verifying `std/hashmap.wilo`'s slot/index helpers (RFC-11) proves both shift safety and `0 <= idx < 32`:

```clojure
(defn ^pure hashmap--bit [^i64 h ^i64 shift] -> i32
  (requires (and (<= 0 shift) (<= shift 60)))
  (ensures [bit] (and (!= bit 0i32) (= (popcnt bit) 1i32)))
  (shl 1i32 (i64->i32 (bit-and (shr-u h shift) 31))))

(defn ^pure hashmap--index [^i32 bitmap ^i32 bit] -> i64
  (requires (= (popcnt bit) 1i32))
  (ensures [idx] (and (<= 0 idx) (< idx 32)))
  (i32->i64-u (popcnt (bit-and bitmap (- bit 1i32)))))
```

Because `hashmap--bit` and `hashmap--index` use `shr-u`, `bit-and`, `shl`, and `popcnt`, `theories.rs` emits exact `BitVec 32`/`BitVec 64` definitions (`bvshl`, `bvlshr`, `bvand`, `wilo_popcnt_bv32`). Z3 discharges both postconditions in `< 20ms`.

---

## 7. Verification Strategy

1. **Semantic equivalence oracle tests (`tests/verify_theories.rs`):**
   - Cross-checks `wilo_tdiv`, `wilo_trem`, `wilo_wrap_i32`, `i32->i64-u`, `shl`/`shr`/`shr-u` (including negative and `>= 64` shift counts), `popcnt`, `clz`, and `ctz` edge cases (`0`, `-1`, `MIN`, `MAX`) against actual `wasmtime` execution results.
2. **Unicode `char` range tests:**
   - Proves `(and (<= 0 (char->i32 c)) (<= (char->i32 c) 1114111))` and `(not (and (<= 55296 (char->i32 c)) (<= (char->i32 c) 57343)))` for arbitrary `^char c`.
3. **Floating-point tests (`--fp-mode exact` vs `--fp-mode abstract`):**
   - In `exact` mode, disproves `(ensures [r] (= x x))` for arbitrary `^f64 x` with counterexample `NaN`, and proves it when `(requires (not (f64-nan? x)))`.
   - In `abstract` mode, verifies polymorphism/pass-through functions over `f64` in `< 10ms`.
4. **Overflow & wrap tests:**
   - Verifies `(/ i64_min -1)` fails `IntOverflow` and `(/ -7 2)` equals `-3` (truncating, not Euclidean `-4`).
