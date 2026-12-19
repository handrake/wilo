# RFC-18: Formal Operational Semantics and Trap-Freedom Safety Obligations

- **Status:** Implemented
- **Date:** 2026-12-19
- **Depends on:** RFC-3 (`docs/rfcs/rfc-3.md`), RFC-5 (`docs/rfcs/rfc-5.md`), RFC-6 (`docs/rfcs/rfc-6.md`), RFC-8 (`docs/rfcs/rfc-8.md`), RFC-11 (`docs/rfcs/rfc-11.md`), RFC-13 (`docs/rfcs/rfc-13.md`), RFC-15 (`docs/rfcs/rfc-15.md`)
- **Target:** Formal big-step operational semantics of Wilo expressions and the exact Safety Verification Condition (VC) table proving a verified / `^total` function can never trap in `wasmtime`

---

## 1. Summary

A formal verifier is only as trustworthy as its semantic model of the target runtime. If the verifier assumes mathematical integer division while Wasm executes `i64.div_s` (trapping on `MIN / -1`), or misses `str-slice` UTF-8 boundary traps or `i64` offset-addition overflow in multi-byte `bytes` reads, a "verified" program can still crash in `wasmtime`.

RFC-18 fixes the **exact operational semantics** of Wilo's expression calculus and every built-in operation—matching `src/emit_wat/` instruction-for-instruction—and defines the complete catalog of **Safety Verification Conditions (VCs)** in `src/verify/safety.rs`:

1. **Big-step operational semantics:** Deterministic left-to-right call-by-value evaluation `⟨e, ρ, σ⟩ ⇓ r` where `r ∈ Val ∪ {Trap}`.
2. **Exact machine semantics for every primitive:** Two's-complement wrapping for `i32`/`i64` arithmetic and `abs`, masked shifts (`& 31` / `& 63`), IEEE-754 floats, saturating float-to-int (`trunc_sat`), and exact trap predicates for `/` and `%`.
3. **Complete Safety VC table:** Exact logical preconditions for every trapping built-in (`div`/`rem`, `i32->char`, `array-*`, `str-*` including known-issue `#005` UTF-8 boundaries, `bytes-*` without `i64` overflow, `assert`, and `unreachable`).
4. **Trap-freedom soundness target:** Proving all Safety VCs (plus termination for recursive functions) guarantees that executing the compiled `.wat` in `wasmtime` never executes `unreachable` or a trapping Wasm instruction.

### Goals (Milestone 18)
- Establish the single authoritative specification of Wilo's runtime semantics shared by `src/emit_wat/` and the Phase 2 SMT encoder.
- Enumerate every `PurePartial` trap condition in `src/verify/safety.rs` with zero ambiguity or `i64` overflow bugs.
- Align `str-slice` safety VCs and runtime `$str_slice` behavior to resolve known-issue `#005` (`docs/known-issues.md`) so `str` is provably always valid UTF-8.

### Non-Goals (Deferred to Future RFCs)
- Modeling host out-of-memory (WasmGC heap exhaustion) or non-tail call-stack exhaustion (treated as external resource limits outside logical trap-freedom; tail-recursive functions run in `O(1)` stack via `return_call`).
- Opt-in signed overflow-freedom mode (`^no-overflow`, where wrapping `+`/`-`/`*` also emits range VCs — deferred to Phase 4).
- SMT-LIB2 encoding of bitvectors, IEEE-754 floats, and sequences (Phases 2 and 4).

---

## 2. Big-Step Operational Semantics of Wilo Expressions

Let `ρ` be an immutable lexical environment mapping local variables to values `Val`, and `σ` be the host/builder state (untouched by `^pure` code). Evaluation `⟨e, ρ, σ⟩ ⇓ (r, σ')` produces either a value `v ∈ Val` or `Trap`:

- **Evaluation order (strict left-to-right):**
  - Function calls `(f e1 ... en)`: evaluate `f`, then `e1`, ..., then `en` strictly left-to-right; if any subexpression yields `Trap`, the whole expression immediately yields `Trap` without evaluating subsequent arguments.
  - Tuples `(tuple e1 ... en)`, arrays `(array e1 ... en)`, record/ADT constructors `(C e1 ... en)`: evaluate fields strictly left-to-right.
  - `(let [x1 e1 ... xn en] b1 ... bk)`: evaluate `e1` through `en` sequentially (extending `ρ` after each), then evaluate `b1 ... bk` sequentially, returning the value of `bk`.
  - `(do e1 ... ek)`: evaluate `e1 ... ek` left-to-right (preserving side effects and traps even for `unit`-typed subexpressions), returning the value of `ek`.
  - `(if c t e)`: evaluate `c`; if `true`, evaluate **only** `t`; if `false`, evaluate **only** `e` (so Safety VCs inside `t` assume `c = true`, and inside `e` assume `c = false`).
  - `(match s [p1 b1] ... [pm bm])`: evaluate `s`; select the first matching arm `pi` top-to-bottom and evaluate `bi` under path assumption `matches(s, pi) ∧ ¬matches(s, p1) ∧ ... ∧ ¬matches(s, p_{i-1})`. Because `src/typecheck/pattern.rs` enforces exhaustiveness (RFC-2), **pattern matching never traps** on well-typed programs.
  - `(letrec [f1 (fn ...) ... fk (fn ...)] body)`: allocates mutually recursive closures without invoking bodies (never traps).
  - `(as T e)`: pure type annotation, identical runtime semantics to `e`.
  - **Proper tail calls:** Tail calls (`return_call` / `return_call_ref`) have identical big-step denotation to regular calls while executing in `O(1)` stack space.

---

## 3. Exact Primitive Semantics

### 3.1 Fixed-Width Integers (`i32`, `i64`)
- **Wrapping operations (never trap):** `+`, `-`, `*`, unary `-` (`neg`), `abs`, `min`, `max`, `i64->i32` (`i32.wrap_i64`), `i32->i64` (`i64.extend_i32_s`), `i32->i64-u` (`i64.extend_i32_u`).
  - All arithmetic wraps modulo `2^32` (`i32`) or `2^64` (`i64`) in two's complement.
  - Note: `$i32_abs(i32::MIN) == i32::MIN` and `$i64_abs(i64::MIN) == i64::MIN` (because `0 - MIN == MIN` in wrapping arithmetic, matching `src/emit_wat/wat/runtime_shims.wat`).
- **Bitwise & shift operations (never trap):** `bit-and`, `bit-or`, `bit-xor`, `bit-not`, `clz`, `ctz`, `popcnt`, `shl`, `shr-u`, `shr-s`, `rotl`, `rotr`.
  - Shift and rotate counts are masked modulo bit width per the WebAssembly core spec: `k & 31` for `i32` (`i32.shl`, `i32.shr_u`, `i32.shr_s`, `i32.rotl`, `i32.rotr`) and `k & 63` for `i64`. No over-shift trap or undefined behavior exists.
- **Signed division `/` and remainder `%` (may trap):**
  - Emitted as `i32.div_s`, `i64.div_s`, `i32.rem_s`, `i64.rem_s` (truncation toward zero: `a = b * trunc(a / b) + (a % b)`).
  - **`/` traps** iff `b == 0` **or** `(a == MIN ∧ b == -1)`.
  - **`%` traps** iff `b == 0`. *(Per the WebAssembly spec, `rem_s(MIN, -1)` returns `0` without trapping; the Safety VC reflects Wasm's exact semantics.)*

### 3.2 Floating-Point (`f32`, `f64`) & Conversions
- **IEEE-754 arithmetic (never traps):** `+`, `-`, `*`, `/`, `neg`, `sqrt`, `floor`, `ceil`, `trunc`, `nearest`, `abs`, `min`, `max`, `f32->f64`, `f64->f32`, `i32->f32`, `i32->f64`, `i64->f32`, `i64->f64` follow WebAssembly IEEE-754 semantics (`±Inf` / `NaN`, no hardware exceptions).
- **Float-to-int conversions (saturating — never trap):**
  - `f32->i32`, `f32->i64`, `f64->i32`, `f64->i64` emit WebAssembly **nontrapping saturating truncation** (`i32.trunc_sat_f32_s`, `i64.trunc_sat_f32_s`, `i32.trunc_sat_f64_s`, `i64.trunc_sat_f64_s` in `src/emit_wat/expr.rs`):
    - `NaN` maps to `0`.
    - Values `>= MAX` clamp to `MAX`; values `<= MIN` clamp to `MIN`.
  - Consequently, float-to-int conversions are `PureTotal` and require no trap-freedom VC. Callers wanting exact (non-saturating) range guarantees express them explicitly in `requires` (e.g., `(not (= x x))` check / finiteness bounds).
- **Character conversions:**
  - `char->i32` is a zero-cost total identity (`PureTotal`).
  - `i32->char` (`$i32_to_char`) **traps** iff `c` is not a Unicode scalar value: `c < 0 ∨ c > 0x10FFFF ∨ (0xD800 <= c ∧ c <= 0xDFFF)`.

---

## 4. Complete Safety Verification Condition (VC) Table

For every `PurePartial` operation reached under path condition `PC`, `src/verify/safety.rs` emits the corresponding `SafetyTrapFree` (or `Assertion`) obligation `PC ==> Guard`, expressed in exact `int` arithmetic where overflow could otherwise occur (`I32_MAX = 2147483647`):

| Operation | Exact Safety VC (`Guard`) | Matches WAT Source |
| :--- | :--- | :--- |
| `(/ a b)` (`i32`) | `b != 0i32 ∧ ¬(a = -2147483648i32 ∧ b = -1i32)` | `i32.div_s` |
| `(/ a b)` (`i64`) | `b != 0 ∧ ¬(a = -9223372036854775808 ∧ b = -1)` | `i64.div_s` |
| `(% a b)` (`i32`/`i64`) | `b != 0` | `i32.rem_s` / `i64.rem_s` |
| `(i32->char c)` | `0i32 <= c ∧ c <= 1114111i32 ∧ ¬(55296i32 <= c ∧ c <= 57343i32)` | `$i32_to_char` |
| `(array-make n v)` | `0 <= n ∧ n <= 2147483647` | `emit_array_make` |
| `(array-init n f)` | `0 <= n ∧ n <= 2147483647` *(plus `f(i)` safety for `0 <= i < n`)* | `emit_array_init` |
| `(array-get a i)` | `0 <= i ∧ i < (array-len a)` | `emit_array_get` |
| `(array-set a i v)` | `0 <= i ∧ i < (array-len a)` | `emit_array_set` |
| `(array-remove a i)` | `0 <= i ∧ i < (array-len a)` | `emit_array_remove` |
| `(array-insert a i v)` | `0 <= i ∧ i <= (array-len a) ∧ (+ (i64->int (array-len a)) 1) <= 2147483647` | `emit_array_insert` |
| `(array-slice a s e)` | `0 <= s ∧ s <= e ∧ e <= (array-len a)` | `emit_array_slice` |
| `(array-concat a b)` | `(+ (i64->int (array-len a)) (i64->int (array-len b))) <= 2147483647` | `emit_array_concat` |
| `(array-push a v)` | `(+ (i64->int (array-len a)) 1) <= 2147483647` | `emit_array_push` |
| `(str-byte-at s i)` | `0 <= i ∧ i < (str-len s)` | `$str_byte_at` |
| `(str-concat a b)` | `(+ (i64->int (str-len a)) (i64->int (str-len b))) <= 2147483647` | `$str_concat` |
| `(str-slice s lo hi)` | `0 <= lo ∧ lo <= hi ∧ hi <= (str-len s)` **∧** `(lo < (str-len s) ==> (bit-and (str-byte-at s lo) 192i32) != 128i32)` **∧** `(hi < (str-len s) ==> (bit-and (str-byte-at s hi) 192i32) != 128i32)` | `$str_slice` + known-issue `#005` / RFC-8 UTF-8 boundary invariant |
| `(bytes-get b i)` | `0 <= i ∧ i < (bytes-len b)` | `$bytes_get` |
| `(bytes-get-i32-le/be b i)` | `0 <= i ∧ (+ (i64->int i) 4) <= (i64->int (bytes-len b))` | `$bytes_get_i32_*` (`i <= len - 4`, no `i64` overflow) |
| `(bytes-get-i64-le/be b i)` | `0 <= i ∧ (+ (i64->int i) 8) <= (i64->int (bytes-len b))` | `$bytes_get_i64_*` (`i <= len - 8`, no `i64` overflow) |
| `(bytes-slice b lo hi)` | `0 <= lo ∧ lo <= hi ∧ hi <= (bytes-len b)` | `$bytes_slice` |
| `(bytes-concat a b)` | `(+ (i64->int (bytes-len a)) (i64->int (bytes-len b))) <= 2147483647` | `$bytes_concat` |
| `(bytes-to-str b)` | `(bytes-valid-utf8? b)` | `$bytes_to_str` |
| `(assert cond)` | `cond` *(emitted as `ObligationKind::Assertion`)* | `emit_expr(Assert)` |
| `(unreachable)` | `false` *(proves current `PC` is unsatisfiable / dead code)* | `unreachable` |

*Note on `str-slice` and known-issue `#005`:* RFC-8 specifies that every `str` is strictly valid UTF-8, while `$str_slice` in `src/emit_wat/wat/string_helpers.wat` currently checks byte bounds only (`docs/known-issues.md`, `#005`). Implementing RFC-18's UTF-8 boundary VC alongside the `O(1)` continuation-byte guard (`(b & 0xC0) != 0x80`) in `$str_slice` keeps the operational semantics and the verifier strictly sound and aligned.

*Note on `bytes-builder-*` (`Effectful`):* Mutable builder operations additionally require `!frozen(b)` plus `0 <= n <= 2147483647` / bounds checks matching `bytes_builder_helpers.wat`; because `bytes-builder-*` is `Effectful` (RFC-13), its stateful typestate VCs are handled in Phase 4 rather than `^pure`/`^total` safety checking.

---

## 5. `SafetyObligation` Representation (`src/verify/safety.rs`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SafetyReason {
    DivByZero,
    DivMinOverflow,
    RemByZero,
    InvalidUnicodeScalar,
    ArrayBounds,
    LengthOverflowI32Max,
    StrBounds,
    StrUtf8Boundary,
    BytesBounds,
    BytesInvalidUtf8,
    AssertFailed,
    ReachableUnreachable,
}

#[derive(Debug, Clone)]
pub struct SafetyObligation {
    pub function: String,
    pub reason: SafetyReason,
    pub guard: TypedExpr, // Spec-context boolean expression representing `Guard`
    pub span: Span,
}
```

`src/verify/safety.rs` collects all `SafetyObligation`s for every `^total` function (and optionally for all verified `defn`s under `wilo verify`), attaching each obligation's exact source span and `SafetyReason` for diagnostic reporting and Phase 2 SMT discharge.

---

## 6. End-to-End Example

```clojure
;; Reading a 12-byte big-endian frame header (4-byte magic + 8-byte payload-len)
;; with zero possible runtime traps:
(defn ^total read-header-len [^bytes buf ^i64 off] -> i64
  (requires
    (<= 0 off)
    (<= (+ (i64->int off) 12) (i64->int (bytes-len buf))))
  (let [magic (bytes-get-i32-be buf off)
        plen  (bytes-get-i64-be buf (+ off 4))]
    ;; Generated Safety VCs:
    ;;  1. BytesBounds (bytes-get-i32-be): 0 <= off && off + 4 <= bytes-len(buf)  [valid]
    ;;  2. BytesBounds (bytes-get-i64-be): 0 <= off+4 && (off+4) + 8 <= bytes-len(buf) [valid, no i64 overflow since bytes-len <= i32::MAX]
    (if (= magic 1464421455i32)
      plen
      -1)))

(defn ^total safe-ascii-prefix [^str s] -> str
  (requires
    (> (str-len s) 0)
    (< (str-byte-at s 0) 128i32)
    (==> (> (str-len s) 1)
         (!= (bit-and (str-byte-at s 1) 192i32) 128i32)))
  ;; Satisfies both byte bounds [0, 1] and UTF-8 scalar boundary VC!
  (str-slice s 0 1))
```

---

## 7. Verification Strategy

1. **Semantic fidelity tests (`tests/verify_semantics.rs` with `wasmtime`):**
   - For every row of Section 4's Safety VC table, include a pair of runtime `wasmtime` tests:
     - **Boundary-valid input** (e.g., `i64::MIN % -1 == 0`, `f64->i64(NaN) == 0`, `shl 1 64 == 1`, `bytes-get-i64-le` at `len - 8`, `i32->char` at `0xD7FF` and `0xE000`) confirming execution does **not** trap.
     - **Boundary-violating input** (e.g., `i64::MIN / -1`, `i32->char 0xD800`, `bytes-get-i64-le` at `i64::MAX`, `array-insert` at `len + 1`, `str-slice` splitting a 3-byte UTF-8 character) confirming execution **does** trap in `wasmtime`.
2. **Safety VC enumerator tests (`src/verify/safety.rs` unit tests):**
   - Verify every `PurePartial` built-in emits the exact expected `SafetyReason` count and spans; verify `PureTotal` built-ins (`+`, `shl`, `f64->i64`, `abs`, `array-len`) emit zero safety VCs.
   - Verify `(if (= d 0) 0 (/ n d))` associates the `DivByZero` / `DivMinOverflow` VC with the `else` branch path condition.
   - Verify `(unreachable)` emits `SafetyReason::ReachableUnreachable` with guard `false`.
3. **Runtime `$str_slice` alignment:** Update `src/emit_wat/wat/string_helpers.wat` (`$str_slice`) and `docs/known-issues.md` (`#005`) when RFC-18 is implemented so runtime UTF-8 boundary trapping matches Section 4 exactly.
