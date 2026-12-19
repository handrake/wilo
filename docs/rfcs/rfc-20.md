# RFC-20: Zero-Dependency SMT-LIB2 Emitter and External Solver Driver (`z3` / `cvc5`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-12 (`docs/rfcs/rfc-12.md`), RFC-19 (`docs/rfcs/rfc-19.md`)
- **Target:** `std`-only SMT-LIB 2.6 emitter (`src/verify/smt/emit.rs`), external solver process driver (`src/verify/smt/solver.rs`), and `wilo verify` CLI integration

---

## 1. Summary

Wilo's architectural invariant requires `Cargo.toml` to remain strictly `std`-only with zero third-party Rust crates (no `z3-sys`, no `rsmt2`, no FFI bindings or C++ build toolchains). Just as `wilo run` compiles to `.wat` and invokes `wasmtime` via `std::process::Command` (`src/main.rs`), `wilo verify` emits standard **SMT-LIB 2.6** scripts and invokes external SMT solvers (`z3` or `cvc5`) over piped `stdin`/`stdout`.

RFC-20 specifies:
1. **`src/verify/smt/emit.rs`:** A deterministic, zero-dependency SMT-LIB 2.6 script emitter that translates `VcObligation`s (RFC-19) into standalone `.smt2` queries with safe symbol sanitization (`sanitize_smt_ident`), `set-logic`, sort/function declarations, DAG `let`-bindings, negated VC assertions (`(assert (not vc))`), and `(check-sat)` / `(get-model)`.
2. **`src/verify/smt/solver.rs`:** A cross-platform external solver driver supporting `z3` (default) and `cvc5` with piped I/O, wall-clock `--timeout`, deterministic solver resource limits (`--rlimit`), structured `SolverResult` classification, and helpful missing-solver diagnostics mirroring `wasmtime` in `src/main.rs`.
3. **CLI integration (`src/main.rs`):** Adds the `wilo verify [options] <files...>` subcommand and `--emit-smt2` inspection mode so developers and CI can inspect or archive exact solver queries without installing a solver.

### Goals
- Keep `Cargo.toml` 100% `std`-only; zero C/C++ build dependencies.
- Emit valid, human-readable, deterministic SMT-LIB 2.6 accepted identically by `z3` (`>= 4.12`) and `cvc5` (`>= 1.1`).
- Ensure every Wilo identifier (including hyphens, `?`, `!`, `->`, Unicode, and hygiene marks) maps injectively to valid SMT-LIB2 symbols without colliding with SMT keywords or theory names.
- Enforce both hard wall-clock `--timeout` and deterministic `--rlimit` bounds so CI verification never hangs or flakes across machines of different CPU speeds.
- Mirror `wilo run`'s `wasmtime` UX when `z3`/`cvc5` is absent from `PATH`.

### Non-Goals
- Incremental multi-query solver sessions (`push`/`pop`) in the initial driver (one isolated process per VC or batch prevents solver state pollution and simplifies parallel execution in RFC-26).
- Theory-specific encodings for bitvectors, floats, ADTs, or arrays (RFC-21 through RFC-23).
- Parsing `(get-model)` values back into Wilo syntax (RFC-24).

---

## 2. SMT-LIB 2.6 Emitter (`src/verify/smt/emit.rs`)

### 2.1 Query Structure

To prove a verification condition `VC` valid under assumptions `A_1, ..., A_k`, the emitter checks unsatisfiability of the negated implication `A_1 && ... && A_k && (not VC)`:

```smt2
; Wilo Verification Condition: binary-search#3:ArrayBounds
; Source: search.wilo:14:19
(set-option :produce-models true)
(set-option :rlimit 1000000)
(set-logic ALL)

;; 1. Sorts & Algebraic Datatypes (RFC-22, RFC-23)
;; 2. Theory Helpers & Constraint Axioms (RFC-21, RFC-27)
;; 3. Uninterpreted / Spec Functions (`defspec`, `^pure` callees)
;; 4. Function Parameters & Assumptions
(declare-const wilo_xs (WiloArray Int))
(declare-const wilo_i Int)
(assert (<= 0 (wilo_arr_len wilo_xs)))
(assert (and (<= 0 wilo_i) (< wilo_i (wilo_arr_len wilo_xs))))

;; 5. Negated Verification Condition
(assert (not
  (let ((wilo_v1 wilo_i))
    (and (<= 0 wilo_v1) (< wilo_v1 (wilo_arr_len wilo_xs))))))

(check-sat)
```

If `(check-sat)` returns `unsat`, no counterexample exists and the obligation is **Verified**. If it returns `sat`, the driver requests `(get-model)` (or emits `(get-model)` unconditionally in single-shot mode guarded by solver output parsing) and forwards the raw S-expression model to RFC-24.

### 2.2 Logic Selection

| Theory Profile Used in VC | Emitted `set-logic` |
| :--- | :--- |
| Linear integer arithmetic + Bool only | `QF_LIA` (or `AUFLIA` with quantifiers/arrays) |
| Non-linear integer arithmetic (`*`, `/`, `rem`) | `NIA` / `AUFNIA` |
| Bitvectors (`RFC-5` ops) without floats | `AUFBVNIA` / `ALL` |
| Floating-point or algebraic datatypes (`declare-datatypes`) | `ALL` |

Both `z3` and `cvc5` accept `(set-logic ALL)` when datatypes or combined theories are present; narrower logics (`QF_LIA`, `QF_BV`) are selected automatically for quantifier-free primitive VCs to unlock faster solver tactics.

### 2.3 Deterministic Symbol Sanitization (`sanitize_smt_ident`)

Wilo identifiers allow characters (`-`, `?`, `!`, `->`, `*`, `/`, Unicode) that are either special or reserved in SMT-LIB2. `sanitize_smt_ident` provides a collision-free, deterministic mapping:

1. Prefix all user/compiler identifiers with `wilo_` (preventing collisions with SMT-LIB2 keywords such as `let`, `and`, `or`, `not`, `select`, `store`, `Int`, `Bool`, `match`, `as`, `exists`, `forall`).
2. Keep ASCII `[A-Za-z0-9_]` verbatim, except `_` is escaped as `__` when followed by an escape sequence.
3. Encode any other byte/char deterministically (e.g., `-` → `_m`, `?` → `_q`, `!` → `_b`, `>` → `_gt`, `<` → `_lt`, arbitrary Unicode scalar `c` → `_u{hex}_`).
4. Append `_v{VarId}` for SSA-bound locals so shadowed Wilo names never collide.

For example, `(defn valid-utf8? [x] ...)` emits `wilo_valid_m_utf8_q`, and local `x` with `VarId(7)` emits `wilo_x_v7`.

### 2.4 Pretty-Printing & DAG Sharing

`SmtEmitter` writes directly into a `String` buffer (`std::fmt::Write`) with deterministic indentation and declaration ordering (sorted by type/function name rather than `HashMap` iteration order). Deterministic output is critical for content-addressed caching (RFC-26) and reproducible `--emit-smt2` diffs.

---

## 3. External Solver Driver (`src/verify/smt/solver.rs`)

### 3.1 Solver Abstraction & Invocation

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolverKind {
    Z3,
    Cvc5,
}

#[derive(Debug, Clone)]
pub struct SolverConfig {
    pub solver: SolverKind,
    pub binary_override: Option<PathBuf>, // optional WILO_SOLVER_BIN env override
    pub timeout_ms: u64,                  // default: 10_000 ms (--timeout)
    pub rlimit: Option<u64>,              // default: Some(1_000_000) (--rlimit)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SolverResult {
    Unsat,                   // Verified!
    Sat(String),             // Counterexample raw `(model ...)` S-expression
    Unknown(String),         // Reason from `(get-info :reason-unknown)`
    Timeout,                 // Exceeded `--timeout` or `--rlimit`
    Error(String),           // Solver crash, parse error, or unsupported option
}
```

Solver CLI flags mapped per backend:

| Setting | `z3` Arguments | `cvc5` Arguments |
| :--- | :--- | :--- |
| Standard input | `-in -smt2` | `--lang=smt2 --produce-models` |
| Wall-clock timeout (`T` ms) | `-T:{ceil(T/1000)}` + parent watchdog | `--tlimit={T}` + parent watchdog |
| Resource limit (`R`) | `(set-option :rlimit R)` | `--rlimit={R}` |
| Version query (for RFC-26 cache) | `z3 --version` | `cvc5 --version` |

### 3.2 Watchdog & Piped I/O (Zero Dependencies)

Using `std::process::Command` with `Stdio::piped()`:
1. Spawn the solver child process and write the `.smt2` script to `stdin`, then close `stdin` (or keep open only if querying `(get-model)` conditionally after reading the first result line).
2. Read `stdout` and `stderr` on helper threads (`std::thread::spawn`) to avoid pipe deadlocks on large models.
3. Enforce a hard Rust-side deadline (`Instant::now() + Duration::from_millis(timeout_ms)`) polling `child.try_wait()` with short backoff (`1ms` → `10ms`); if exceeded, call `child.kill()` and `child.wait()`, returning `SolverResult::Timeout`.
4. Classify the first non-empty response line:
   - `"unsat"` → `SolverResult::Unsat`
   - `"sat"` → read remaining `(model ...)` output → `SolverResult::Sat(raw_model)`
   - `"unknown"` → extract `:reason-unknown` (mapping `"resourceout"` / `"timeout"` to `SolverResult::Timeout`, else `SolverResult::Unknown(reason)`)
   - `"(error ...)"` or non-zero exit → `SolverResult::Error(detail)`

### 3.3 Graceful Missing-Solver Diagnostics

Mirroring `src/main.rs`'s `wasmtime` handling:

```text
error: failed to invoke SMT solver `z3`: No such file or directory (os error 2)
hint: install z3 (e.g. `brew install z3` or `apt install z3`), pass `--solver cvc5`,
      or use `--emit-smt2` to inspect generated queries without running a solver.
```

---

## 4. CLI Surface (`src/main.rs`)

```text
wilo verify [options] <file.wilo>...

OPTIONS:
  --solver <z3|cvc5>     SMT solver backend (default: z3)
  --timeout <ms>         Per-VC wall-clock timeout in milliseconds (default: 10000)
  --rlimit <n>           Deterministic solver resource limit (default: 1000000; 0 disables)
  --emit-smt2 [dir]      Write generated .smt2 files to dir (or stdout if omitted) and exit
  --fn <name>            Verify only the named function (repeatable)
```

Exit codes:
- `0`: All VCs returned `Unsat` (Verified).
- `1`: At least one VC returned `Sat` (counterexample found) or compile/type/spec error.
- `2`: Verification inconclusive (`Unknown` or `Timeout`) or solver unavailable.

---

## 5. End-to-End Example

```sh
# Inspect generated SMT-LIB2 without invoking a solver
wilo verify --emit-smt2 examples/safe_math.wilo

# Verify using Z3 with deterministic rlimit
wilo verify --solver z3 --rlimit 2000000 std/option.wilo examples/safe_math.wilo

# Cross-check with cvc5
wilo verify --solver cvc5 --timeout 15000 std/option.wilo examples/safe_math.wilo
```

Sample output:
```text
verifying 2 functions (5 obligations) with z3 4.13.0...
  ok  clamp (2 obligations, 14ms)
  ok  safe-div (3 obligations, 18ms)
verified 5/5 obligations in 32ms.
```

---

## 6. Verification Strategy

1. **Sanitizer & emitter unit tests (`src/verify/smt/emit.rs`):**
   - Verifies injectivity of `sanitize_smt_ident` on tricky names (`foo-bar`, `foo_bar`, `valid?`, `i64->i32`, `let`, `select`, Unicode identifiers).
   - Verifies byte-for-byte determinism across repeated emissions.
2. **Driver unit tests (`src/verify/smt/solver.rs`):**
   - Tests response parsing (`unsat`, `sat` + multi-line model, `unknown` + reason, `(error ...)`) using mock scripts/fixtures without requiring `z3` installed.
   - Tests hard watchdog killing a hung mock process within `timeout_ms + slack`.
   - Tests missing binary error message formatting.
3. **Solver integration tests (`tests/verify_smt.rs`):**
   - Automatically skips when neither `z3` nor `cvc5` is on `PATH` (mirroring `wasmtime` detection in `tests/`).
   - Runs simple `unsat` and `sat` VCs against every available solver (`z3`, `cvc5`) and confirms identical verification verdicts.
   - Verifies `wilo verify --emit-smt2` succeeds even with `PATH=""`.
