# RFC-12: Formal Verification Architecture, Specification Erasure, and `wilo verify` Pipeline

- **Status:** Implemented
- **Date:** 2026-12-19
- **Depends on:** RFC-1 (`docs/rfcs/rfc-1.md`), RFC-2 (`docs/rfcs/rfc-2.md`), RFC-3 (`docs/rfcs/rfc-3.md`), RFC-4 (`docs/rfcs/rfc-4.md`), RFC-5 (`docs/rfcs/rfc-5.md`), RFC-8 (`docs/rfcs/rfc-8.md`), RFC-11 (`docs/rfcs/rfc-11.md`)
- **Target:** Master verification architecture (RFC-12–RFC-53), post-typecheck `src/verify/` pipeline with zero-overhead erasure before `src/lower/`, `wilo verify` CLI skeleton, and `VerifyReport` data model

---

## 1. Summary

Wilo's pure immutability, algebraic data types, exhaustive pattern matching, and monomorphic WasmGC compilation make it unusually well-suited for deductive formal verification. Unlike imperative languages that must model aliasing, raw pointer arithmetic, and mutable heap graphs, nearly all Wilo code is referentially transparent value-oriented computation.

RFC-12 defines the **master architecture** for Wilo's formal verification system across a six-phase roadmap (`RFC-12` through `RFC-53`) and establishes the core compiler plumbing required by every subsequent verification RFC:

1. **Zero-dependency compiler invariant:** `Cargo.toml` stays strictly `std`-only. External SMT solvers (`z3`, `cvc5`) are invoked out-of-process via `std::process::Command` over SMT-LIB2 pipes, mirroring how `wilo run` invokes `wasmtime`.
2. **Clean post-typecheck pipeline stage (`src/verify/`):** Verification runs on the Hindley-Milner `TypedProgram` produced by `src/typecheck/`, leaving `src/lexer.rs`, `src/types.rs` core unification, `src/lower/`, and `src/emit_wat/` minimal and decoupled.
3. **Zero-overhead specification erasure:** In default compilation (`wilo build` / `wilo run`), all specification-only constructs (contracts, invariants, `defspec`, ghost code, logical connectives) are erased cleanly before `src/lower/`, producing **byte-for-byte identical** `.wat` output.
4. **Three compilation/verification modes:** `Erased` (default zero-overhead build), `CheckContracts` (runtime assertion instrumentation), and `Verify` (static proof obligation generation and SMT discharge via `wilo verify`).

### Goals (Milestone 12)
- Define the six-phase formal verification roadmap (`RFC-12`–`RFC-53`) and clear module boundaries under `src/verify/`.
- Preserve Wilo's `std`-only `Cargo.toml` and lightweight direct-WAT architecture.
- Guarantee that programs without verification annotations—and annotated programs compiled in default `Erased` mode—emit zero extra WAT instructions, locals, functions, or WasmGC types.
- Add the `wilo verify` CLI subcommand skeleton, flag grammar, exit code contract, and `VerifyReport` data model.

### Non-Goals (Deferred to Subsequent Verification RFCs)
- Implementing the SMT-LIB2 encoder, Z3/CVC5 process driver, or VC generator itself (Phase 2).
- Effect lattice rules (RFC-13), contract syntax (RFC-14), spec logic & `int` (RFC-15), `defspec`/ghost code (RFC-16), data invariants (RFC-17), and trap-freedom VCs (RFC-18).
- Termination measures, structural induction, proof tactics, or proof caching (Phases 3–5).

---

## 2. Six-Phase Formal Verification Roadmap (`RFC-12`–`RFC-53`)

| Phase | RFC Range | Scope |
| :--- | :--- | :--- |
| **Phase 1: Foundations & Spec Language** | RFC-12 – RFC-18 | Pipeline architecture, purity/totality effects, `requires`/`ensures` + `--check-contracts`, spec logic & `int`, `defspec`/ghost erasure, record/ADT invariants, operational semantics & trap-freedom VCs |
| **Phase 2: Core SMT Verification Engine** | RFC-19 – RFC-28 | `VerifyIR` & WP VC generator, `std`-only SMT-LIB2 driver (`z3`/`cvc5`), primitive/BV/float/ADT/array/`str`/`bytes` theories, counterexamples & BMC, incremental caching & fuel, polymorphic & multi-file verification |
| **Phase 3: Termination, Proofs & Advanced Specs** | RFC-29 – RFC-36 | Well-founded `decreases` & `letrec` invariants, `deflemma`/`assert-by`/`calc`, induction automation, triggers & `opaque`/`reveal`, higher-order closure contracts, liquid refinements, relational equivalence (`defequiv`) |
| **Phase 4: Models, Stateful APIs & Resources** | RFC-37 – RFC-42 | Ghost `Seq`/`Map`/`Set` models (`defmodel`), `bytes-builder` typestate, RFC-10 uniqueness bridge, `GhostIO`/`GhostFS` WASI models, constraint laws & `defaxiom`, recursion/tail-call/allocation budgets |
| **Phase 5: Formally Verified Standard Library** | RFC-43 – RFC-47 | `std/spec.wilo` & verified `Option`/`Result`, verified persistent `Vec`, AVL `OrdMap`, HAMT `HashMap`, and binary/UTF-8 codecs (`std/bytes_codec.wilo`) |
| **Phase 6: Proof Kernel & Compiler Soundness** | RFC-48 – RFC-53 | Minimal `std`-only proof kernel, Alethe SMT proof reconstruction, proof-carrying `.wilo.proof` / Wasm custom sections, translation validation for `src/lower/` & `src/emit_wat/`, verified WAT runtime shims |

Phase 1 (RFC-12–RFC-18) is self-contained: users can write full specifications, typecheck and purity-check them, test executable contracts dynamically via `--check-contracts`, and erase them with zero runtime cost before any external SMT solver is required. Phases 2–6 are planned future roadmap phases to be drafted and adopted incrementally after Phase 1 lands.

---

## 3. Compiler Pipeline & Erasure Architecture

### 3.1 Pipeline Integration (`src/lib.rs`)

The verification subsystem slots strictly between `src/typecheck/` and `src/lower/`:

```text
source (.wilo)
  -> src/sexpr.rs          (reader)
  -> src/macro_expand.rs   (hygienic macro expansion, preserving spec forms)
  -> src/parser.rs         (AST with contracts, invariants, defspec, ghost)
  -> src/typecheck/        (Rank-1 HM inference + pattern exhaustiveness)
  -> src/verify/
       ├── effects.rs      (RFC-13: PureTotal / PurePartial / Effectful check)
       ├── spec_check.rs   (RFC-15/16/17: spec-only & ghost non-interference)
       ├── safety.rs       (RFC-18: trap-freedom safety obligation catalog)
       ├── contracts.rs    (RFC-14/17: --check-contracts instrumentation)
       ├── erase.rs        (RFC-12/16: complete spec/ghost erasure)
       └── mod.rs          (VerifyMode, VerifyOptions, VerifyReport, pipeline)
  -> src/lower/            (monomorphization + closure conversion; sees erased IR)
  -> src/emit_wat/         (standalone WasmGC + tail-call .wat)
```

**Architectural invariant:** `src/lower/` and `src/emit_wat/` never handle `defspec`, `forall`, `exists`, `int` (`PrimType::SpecInt`), `ghost`, or `let-ghost`. If any specification-only node survives `src/verify/erase.rs`, it is an internal compiler bug (`unreachable!`), never a user-facing codegen path.

### 3.2 Compilation and Verification Modes

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyMode {
    /// Strip all specs/contracts/ghost code before lowering (default for build/run).
    Erased,
    /// Lower executable requires/ensures/invariants to runtime assertions (RFC-14/17).
    CheckContracts { strict: bool },
    /// Run static verification and discharge obligations via SMT solver.
    Verify,
}
```

- `compile_to_wat(source)` and `compile_sources_to_wat(sources)` in `src/lib.rs` preserve their exact existing signatures and default to `VerifyMode::Erased`.
- New entry points `compile_sources_to_wat_with_options(sources, &CompileOptions)` and `verify_sources(sources, &VerifyOptions) -> Result<VerifyReport, SourceFileError>` expose `--check-contracts` and `wilo verify` without breaking existing library callers or tests.

### 3.3 Zero-Overhead Erasure Guarantee

When `VerifyMode::Erased` is selected:
1. `src/verify/effects.rs` and `src/verify/spec_check.rs` **still run** during `wilo build` and `wilo run` so ill-formed specs, impure contracts, and ghost-to-runtime leaks are caught immediately as compile errors rather than silently ignored.
2. `src/verify/erase.rs` then transforms `TypedProgram` in-place (or produces an erased `TypedProgram`):
   - Removes all `defspec` definitions (`TypedProgram.specs.clear()`).
   - Clears `requires`, `ensures`, and `invariants` from `TypedDefn`, `TypedRecordDef`, and `TypedAdtDef`.
   - Strips ghost parameters, ghost arguments, and ghost fields, rewrites `let-ghost` to its body, and replaces `ghost` expressions with `TypedExprKind::NilLit` (elided by `unit` elision in `src/lower/`).
3. Because `src/lower/` monomorphizes strictly from `main` over the erased `TypedProgram`, a program with specs compiles to the **exact same `.wat` bytes** as the same program with its specs deleted by hand.

---

## 4. `wilo verify` CLI & `VerifyReport` Data Model

### 4.1 CLI Surface (`src/main.rs`)

```text
wilo verify <file.wilo>... [OPTIONS]
  --solver <z3|cvc5|none>   SMT solver backend (default: auto-detect z3, then cvc5)
  --timeout <ms>            Per-obligation solver timeout in milliseconds (default: 5000)
  --rlimit <n>              Deterministic solver resource limit per obligation (RFC-20)
  --fn <name>               Verify only the named top-level defn (repeatable)
  --json                    Emit machine-readable JSON verification report (RFC-26)
  --emit-smt2 [path]        Write generated .smt2 queries to stdout or directory (RFC-20)
```

- In Phase 1 (before Phase 2 implements the SMT backend), `--solver none` (and default Phase 1 execution) runs full frontend verification (parsing, HM typechecking, effect checking, spec/ghost non-interference, and safety/contract obligation enumeration), reporting obligations as `VerifyStatus::Skipped("SMT backend not yet enabled")` unless an error is found.
- `wilo build` and `wilo run` accept `--check-contracts` (and `--check-contracts=strict`) as specified in RFC-14 and RFC-15.

### 4.2 Exit Codes

| Exit Code | Meaning |
| :---: | :--- |
| `0` | All selected obligations passed (`Verified`) or succeeded with zero failures under `--solver none` |
| `1` | One or more proof obligations failed (`Failed`, with counterexample when available) |
| `2` | Frontend error (lex, macro expand, parse, typecheck, effect check, or spec/ghost check error) |
| `3` | Verification incomplete (`Unknown` / `Timeout` / solver binary missing or crashed) |

### 4.3 `VerifyReport` Data Model (`src/verify/mod.rs`)

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SolverKind {
    Z3,
    Cvc5,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ObligationKind {
    Precondition,       // caller establishes callee's `requires`
    Postcondition,      // body establishes `ensures`
    DataInvariant,      // constructor establishes record/ADT `invariant`
    SafetyTrapFree,     // RFC-18 trap-freedom VC (div-by-zero, bounds, UTF-8, etc.)
    Assertion,          // explicit `(assert ...)` or `(unreachable)`
    Termination,        // Phase 3 `decreases` obligation
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VerifyStatus {
    Verified,
    Failed { counterexample: Option<String> },
    Unknown { reason: String },
    Timeout,
    Skipped { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObligationResult {
    pub function: String,
    pub kind: ObligationKind,
    pub label: String,
    pub span: Span,
    pub status: VerifyStatus,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub solver: SolverKind,
    pub obligations: Vec<ObligationResult>,
}
```

External solver invocation (Phase 2+) uses `std::process::Command` with piped `stdin`/`stdout`/`stderr` and zero third-party crates, matching `src/main.rs`'s `wasmtime` invocation pattern.

---

## 5. End-to-End Example

```clojure
;; Checked statically by `wilo verify`, tested dynamically by `wilo run --check-contracts`,
;; and erased with zero WAT overhead by `wilo build` / `wilo run`.
(defn ^total clamp [^i64 x ^i64 lo ^i64 hi] -> i64
  (requires (<= lo hi))
  (ensures [res]
    (<= lo res)
    (<= res hi))
  (if (< x lo)
    lo
    (if (> x hi) hi x)))

(defn main []
  (print-i64 (clamp 42 0 10))
  (println ""))
```

- `wilo build app.wilo` validates types, purity, and spec well-formedness, erases `requires`/`ensures`, and emits the exact same `.wat` as `clamp` without contracts.
- `wilo run --check-contracts app.wilo` instruments `requires` and `ensures` as runtime assertions.
- `wilo verify app.wilo` checks all obligations and emits a structured `VerifyReport`.

---

## 6. Verification Strategy

1. **Zero-dependency check:** Verify `Cargo.toml` retains zero `[dependencies]` entries and `cargo check` / `cargo test` build cleanly with zero warnings.
2. **Erasure equivalence tests (`tests/verify_pipeline.rs`):**
   - Compile annotated programs (contracts, invariants, `defspec`, `ghost`, `let-ghost`) in `VerifyMode::Erased` and assert the emitted `.wat` string is **byte-for-byte identical** to the manually stripped source.
   - Verify `CompileError` spans across multi-file `verify_sources` invocations map back to the exact source file and byte range (reusing `run_multi_source` span remapping in `src/lib.rs`).
3. **CLI & exit code tests (`tests/verify_cli.rs`):**
   - Test `wilo verify --solver none`, `--fn <name>`, `--json`, unknown flags, missing files, and exit codes `0`, `2`, `3`.
   - Test that `wilo build` / `wilo run` still reject malformed specs (exit non-zero) even though valid specs are erased.
