# RFC-24: Counterexample Extraction, Value Reconstruction, and Source-Mapped Diagnostics

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-20 (`docs/rfcs/rfc-20.md`), RFC-21 (`docs/rfcs/rfc-21.md`), RFC-22 (`docs/rfcs/rfc-22.md`), RFC-23 (`docs/rfcs/rfc-23.md`)
- **Target:** Zero-dependency SMT-LIB2 `(get-model)` parser, Wilo value reconstructor, and path-annotated verification diagnostics (`src/verify/smt/model.rs`)

---

## 1. Summary

When an SMT solver returns `sat` for a negated verification condition, raw `(get-model)` output is notoriously hostile to developers: mangled symbol names (`wilo_xs_v3`), solver-internal lambda arrays (`(store ((as const (Array Int Int)) 0) 0 42)`), bitvector hex literals (`#xffffffff`), floating-point bit patterns (`(fp #b0 #b10000000 #b00000000000000000000000)`), and arbitrary out-of-bounds array entries.

Because Wilo is a Lisp with a built-in zero-dependency S-expression reader (`src/sexpr.rs`), parsing SMT-LIB2 `(get-model)` output requires **zero external crates**.

RFC-24 specifies `src/verify/smt/model.rs`:
1. **SMT-LIB2 model S-expression parser:** Reuses/extends `src/sexpr.rs` (handling SMT-LIB2 `#x`/`#b` bitvector literals, `|quoted symbols|`, and `(- n)` negative literals) to extract `(define-fun name () Sort val)` and `(define-fun name ((x Sort)) Sort body)` definitions.
2. **Concrete Wilo value reconstruction (`WiloValue`):** Translates SMT values back into valid, readable Wilo surface expressions for primitives (`i32`, `i64`, `f32`, `f64`, `bool`, `char`, `unit`, `int`), bitvectors, tuples, records, ADTs, `(array T)` (sliced strictly to `0..len`!), `str` (rendered as UTF-8 string literals), and `bytes`.
3. **Branch trace & intermediate binding evaluation:** Evaluates the failing execution path through `if`/`match` guards and `let` bindings so the diagnostic shows *which branch was taken* and *what intermediate values triggered the failure*.
4. **Source-mapped compiler diagnostics:** Formats counterexamples using Wilo's existing `CompileError` / `Span` rendering (`src/span.rs` and multi-file range mapping in `src/lib.rs`).

### Goals
- Keep parsing and reconstruction 100% `std`-only by building on `src/sexpr.rs`.
- Reconstruct concrete values for every Wilo type supported in RFC-21 through RFC-23, emitting syntax that is valid Wilo (directly consumable by RFC-25's `--emit-repro`).
- Support both `z3` and `cvc5` model formats (including `z3`'s `((as const ...) ...)` arrays, `cvc5`'s `(store ...)` / `(lambda ...)` arrays, and `define-fun` helper references).
- Display concise, actionable diagnostics with primary obligation span, related contract/invariant span, concrete parameter inputs, and taken branch/local trace.

### Non-Goals
- Interactive step-through debugger or TUI.
- Reconstructing arbitrary higher-order closure bodies beyond finite input-output tables (`(fn [x] ...)` rendered as `<fn: 0 -> 1, _ -> 0>`).

---

## 2. SMT Model S-Expression Parser (`src/verify/smt/model.rs`)

### 2.1 Extending `src/sexpr.rs` vs Dedicated SMT Reader

SMT-LIB2 is S-expression-based, but has minor lexical differences from Wilo source:
- Line comments start with `;` (same as Wilo).
- Bitvector literals use `#xDEADBEEF` and `#b1010`.
- Quoted symbols use `|...|` (e.g., `|foo bar|`).
- Underscore indexed identifiers use `(_ bv42 64)` and `(_ NaN 11 53)`.
- Negative integers appear as lists `(- 42)` rather than negative tokens.

`src/verify/smt/model.rs` provides a compact ~120-line `SmtSExpr` reader reusing `src/sexpr.rs`'s delimiter/string scanning helpers (without complicating Wilo's user lexer in `src/lexer.rs`).

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum SmtSExpr {
    Symbol(String),
    Int(i128),
    BitVec { value: u128, width: u32 },
    Decimal(String),
    Str(String),
    List(Vec<SmtSExpr>),
}

pub struct ParsedModel {
    pub constants: HashMap<String, SmtSExpr>,
    pub functions: HashMap<String, (Vec<(String, SmtSExpr)>, SmtSExpr)>,
}
```

Both `z3` (`(model (define-fun ...))` or `((define-fun ...))`) and `cvc5` (`(\n(define-fun ...)\n)`) top-level model wrappers are normalized transparently into `ParsedModel`.

---

## 3. Reconstructing `WiloValue`

```rust
#[derive(Debug, Clone, PartialEq)]
pub enum WiloValue {
    I32(i32),
    I64(i64),
    MathInt(i128),
    F32(f32),
    F64(f64),
    Bool(bool),
    Char(char),
    Unit,
    Str(String),
    Bytes(Vec<u8>),
    Tuple(Vec<WiloValue>),
    Record { name: String, fields: Vec<(String, WiloValue)> },
    Variant { adt: String, ctor: String, args: Vec<WiloValue> },
    Array { elem_ty: Type, len: usize, elems: Vec<WiloValue>, truncated: bool },
    Symbolic(String), // fallback for uninterpreted sorts (RFC-27) or abstract floats
}
```

### 3.1 Per-Type Reconstruction Rules

- **`i32` / `i64` / `int`:** Evaluates `Int(n)`, `(- n)`, or `BitVec { value, width }` (interpreting two's-complement sign bit for `i32`/`i64`).
- **`f32` / `f64`:** Evaluates `(_ +zero ...)`, `(_ -zero ...)`, `(_ +oo ...)`, `(_ -oo ...)`, `(_ NaN ...)`, and `(fp #bS #bE #bM)` by assembling the exact IEEE-754 bit pattern into `f32::from_bits` / `f64::from_bits`.
- **`char`:** Converts Unicode scalar integer via `char::from_u32(n)`.
- **`unit`:** `wilo_nil` → `WiloValue::Unit` (formatted as `nil`).
- **Tuples / Records / ADTs:** Strips `wilo_mk_*` / `wilo_ctor_*` prefixes using the reverse symbol table from `SmtEmitter` (RFC-20/RFC-22) and recursively reconstructs every field.
- **`(array T)` (RFC-23):**
  1. Extracts `len` from `(wilo_mk_arr_T len data)`.
  2. Evaluates `data` (a nested chain of `(store base idx val)`, `((as const ...) default)`, or `(lambda ((i Int)) body)`) at concrete indices `0, 1, ..., min(len, MAX_DISPLAY_LEN) - 1` (default `MAX_DISPLAY_LEN = 16`, setting `truncated = len > 16`).
  3. For `(array unit)`, reconstructs `len` copies of `nil` (or `(array-make len nil)`).
- **`bytes` and `str`:** Extracts `0..len` bytes into `Vec<u8>`. For `str`, decodes via `String::from_utf8` and renders as a quoted Wilo string literal (e.g., `"한글"`). For `bytes`, renders as `(bytes-from-str "...")` when printable ASCII or hex byte list `[0x00 0xff ...]`.
- **Uninterpreted sorts (RFC-27):** Solver-generated abstract values (`A!val!0`, `@uc_A_0`) are normalized into clean deterministic placeholders (`<a#0>`, `<a#1>`).

---

## 4. Execution Path & Local Trace

During VC generation (RFC-19), each `VExpr::Let`, `VExpr::If`, and `VExpr::Match` records a trace descriptor (`TracePoint { var, name, kind, span }`). When a VC fails with `Sat(model)`:
1. Reconstruct every function parameter `(param_name, WiloValue)`.
2. Walk the `VerifyIR` body top-down using the concrete SMT assignments:
   - Record which `if` branch (`then` / `else`) or `match` arm (`arm #k: (Some x)`) was active in the model.
   - Record intermediate `let` and `let-ghost` bindings evaluated along the active path (skipping dead branches).
3. Attach the reconstructed trace to `VerificationFailure`:

```rust
pub struct VerificationFailure {
    pub obligation_id: String,
    pub fn_name: String,
    pub kind: VcKind,
    pub span: Span,
    pub related_span: Option<Span>,
    pub message: String,
    pub inputs: Vec<(String, WiloValue)>,
    pub trace: Vec<TraceStep>,
}
```

---

## 5. Source-Mapped Diagnostic Format

Extending `src/span.rs` and `src/lib.rs` multi-file span resolution:

```text
search.wilo:14:21: verify error [ArrayBounds]: array index may be out of bounds in `binary-search`
  |
 14 |     (let [mid (/ (+ lo hi) 2)]
 15 |       (let [val (array-get xs mid)]
    |                 ^^^^^^^^^^^^^^^^^^ index `mid` may equal `(array-len xs)`
  |
  = note: failing condition: (and (<= 0 mid) (< mid (array-len xs)))
  = counterexample inputs:
      xs = (array 10 20)    ;; len = 2
      lo = 2
      hi = 2
  = execution trace:
      line 14: mid = 2
      line 15: array-get index 2 >= array-len 2
  = help: tighten `(requires (< lo (array-len xs)))` or run with `--emit-repro repro.wilo`
```

When `related_span` is present (e.g., failing a callee's `(requires ...)` or a record's `(invariant ...)`), a secondary snippet points directly to the violated contract or invariant definition.

---

## 6. Verification Strategy

1. **Model parser unit tests (`src/verify/smt/model.rs`):**
   - Snapshot tests parsing real `z3` and `cvc5` `(get-model)` outputs covering negative ints, bitvectors (`#x80000000`, `#b101`), IEEE-754 floats (`NaN`, `-0.0`, `+oo`, normal values), nested `store`/`as const` arrays, `lambda` arrays, records, ADTs, and quoted symbols.
2. **Value reconstruction round-trip tests:**
   - Verifies reconstructed `WiloValue` displays as syntactically valid Wilo (`sexpr::read` + `parser::parse_sexprs` succeeds on every non-symbolic value).
3. **Diagnostic golden tests (`tests/verify_diagnostics.rs`):**
   - Verifies exact line/column numbers (including multi-file inputs via `src/lib.rs` and Unicode source lines matching `src/span.rs` tests), parameter values, branch trace, and `related_span` rendering for `ArrayBounds`, `DivByZero`, `Precondition`, `Postcondition`, and `Invariant` failures.
4. **Large array truncation test:**
   - Verifies a counterexample array of length `1_000_000` formats instantaneously with `... (999984 more elements)` rather than OOMing.
