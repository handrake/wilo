# RFC-85: Kani Bounded Model Checking for Compiler Core Kernels

- **Status:** Implemented
- **Date:** 2026-12-19
- **Depends on:** RFC-1 (`docs/rfcs/rfc-1.md`), RFC-2 (`docs/rfcs/rfc-2.md`), RFC-8 (`docs/rfcs/rfc-8.md`), RFC-11 (`docs/rfcs/rfc-11.md`)
- **Target:** Zero-dependency `#[cfg(kani)]` bounded model checking proof harnesses for Rust compiler core kernels (`src/types.rs`, `src/span.rs`, `src/scope.rs`, `src/typecheck/pattern.rs`, `src/typecheck/scc.rs`, `src/lower/registry.rs`, `src/emit_wat/types.rs`) and a dedicated CI verification workflow (`.github/workflows/kani.yml`)

---

## 1. Summary

Wilo's compiler is a ~12k-LOC `std`-only Rust codebase whose correctness depends on tight algebraic, structural, and termination invariants across type constraints, UTF-8 span slicing, RAII undo-log scopes, pattern exhaustiveness matrices, Tarjan SCC ordering, recursive type interning, and WAT escaping. While unit tests and `wasmtime` end-to-end integration tests catch concrete regressions, subtle edge cases can still slip past example-based tests—as demonstrated by verified compiler bugs tracked in `docs/known-issues.md` (e.g., duplicate recursive array interning `#001` and non-regular recursive generic stack overflow `#002`).

RFC-85 specifies **Stage 2** of Wilo's compiler assurance strategy: integrating **Kani** (AWS's Rust bounded model checker built on CBMC) directly into the compiler's core Rust kernels via `#[cfg(kani)]` proof harnesses, while **strictly preserving Wilo's zero external crate dependency invariant** in `Cargo.toml`.

> **Scope distinction from RFC-12–RFC-53:** RFC-12 through RFC-53 specify formal verification of *user-written Wilo programs* (`wilo verify`, contracts, ghost specs, SMT discharge). RFC-85 is orthogonal: it formally verifies the *Rust implementation of the Wilo compiler itself*—sitting between Stage 1 (grammar-aware fuzzing & differential testing against `wasmtime`) and Stage 3 (full deductive or proof-assistant mechanization of language metatheory, such as RFC-10 uniqueness soundness in Lean 4 or Verus).

### Goals
- Formally verify bounded panic-freedom, arithmetic safety, and functional invariants for Wilo's highest-leverage Rust compiler kernels using `cargo kani`.
- Preserve **zero external Rust crate dependencies**: `Cargo.toml`'s `[dependencies]` and `[dev-dependencies]` remain empty; standard `cargo build`, `cargo test`, `cargo clippy`, and `cargo check` work identically without Kani installed.
- Keep `RUSTFLAGS="-D warnings"` and `cargo clippy --all-targets -- -D warnings` completely clean by declaring `cfg(kani)` via Cargo's `check-cfg` lint configuration.
- Establish clear state-space bounds (`#[kani::unwind(N)]`, finite key domains, deterministic hashers inside proofs) so every proof harness terminates reliably within predictable CI time budgets.
- Provide a dedicated, non-blocking-by-default GitHub Actions workflow (`.github/workflows/kani.yml`) pinned to a specific Kani release.

### Non-Goals
- Full-compiler end-to-end equivalence proofs from arbitrary Wilo source text to WasmGC operational semantics (infeasible for bounded model checking due to state explosion; better suited to Stage 1 fuzzing and Stage 3 proof assistants).
- Replacing unit tests, `wasmtime` integration tests, or grammar-aware fuzzing.
- Introducing `unsafe` Rust or external verification-crate dependencies into `Cargo.toml`.
- Verifying Wasmtime or third-party WebAssembly runtimes.

---

## 2. Architectural Constraints & Zero-Dependency Policy

Wilo's `AGENTS.md` mandates a `std`-only compiler with zero third-party crates and zero compiler warnings. Kani fits this invariant cleanly because the `kani` crate and `#[cfg(kani)]` attribute are injected automatically by the `cargo kani` driver only during verification runs.

### 2.1 Cargo Lint Configuration (`check-cfg`)

Modern `rustc` warns on unknown `cfg(...)` conditions under `-D warnings`. To allow `#[cfg(kani)]` modules in `src/` without suppressing unrelated lints or adding crates, `Cargo.toml` adds only a built-in lint configuration:

```toml
[lints.rust]
unexpected_cfgs = { level = "warn", check-cfg = ['cfg(kani)'] }
```

This introduces zero dependencies, compiles cleanly on stable `rustc` without Kani installed, and keeps CI's `RUSTFLAGS: -D warnings` and `cargo clippy --all-targets -- -D warnings` green.

### 2.2 Harness Placement & Visibility

Proof harnesses live inside private `#[cfg(kani)] mod kani_proofs { ... }` submodules at the bottom of each verified source file (mirroring existing `#[cfg(test)] mod tests`). Keeping harnesses co-located with the target module avoids exposing internal helpers (`pub(crate)` / `pub`) solely for verification.

---

## 3. Target Compiler Kernels & Proof Obligations

Kani excels on pure or self-contained kernels with bounded state spaces, and struggles with symbolic `String` allocations and `HashMap` `RandomState` hashing. Accordingly, RFC-85 targets six high-value kernels ordered from pure algebraic logic to bounded stateful structures.

### 3.1 Constraint Bitmask Lattice (`src/types.rs`)

`Constraint` encodes primitive type sets as a 16-bit mask (`BIT_I32` through `BIT_BYTES_BUILDER`, with named masks `INT`, `FLOAT`, `NUM`, `ORD`, `EQ`, `HASH`) plus `Constraint::Any`. Every unification step and numeric default depends on its algebraic soundness.

| Harness | Input Domain | Proven Property |
| :--- | :--- | :--- |
| `verify_constraint_intersect_lattice` | Arbitrary valid `Constraint` values `a, b, c` (10-bit mask subset or `Any`) | Commutativity (`a ∩ b == b ∩ a`), associativity (`(a ∩ b) ∩ c == a ∩ (b ∩ c)`), idempotence (`a ∩ a == Some(a)`), and `Any` identity (`Any ∩ a == Some(a)`). |
| `verify_constraint_intersect_soundness` | Arbitrary valid `a, b` and `p: PrimType` | `a.intersect(b) == Some(c)` implies `c.allows_prim(p) == (a.allows_prim(p) && b.allows_prim(p))`; `a.intersect(b) == None` iff no `PrimType` is allowed by both `a` and `b`. |
| `verify_constraint_default_prim_sound` | Arbitrary valid `c: Constraint` | If `c.default_prim() == Some(p)`, then `c.allows_prim(p)` is `true`; every singleton mask `Prims(prim_bit(p))` defaults to `Some(p)`; `MASK_INT` and `MASK_NUM` default to `Some(I64)`; `MASK_FLOAT` defaults to `Some(F64)`. |
| `verify_constraint_hierarchy` | All `p: PrimType` | `INT ⊂ NUM ⊂ ORD ⊂ EQ`, `FLOAT ⊂ NUM`, `INT ⊂ HASH`, `HASH ⊂ EQ`, and `BytesBuilder` is excluded from `EQ`, `ORD`, and `HASH`. |
| `verify_sanitize_wat_char_exhaustive` | All `ch: char` (1,112,064 Unicode scalars) | Panic-freedom; output length `1..=7`; every emitted byte is in `[A-Za-z0-9_]`; leading ASCII digit iff `ch.is_ascii_digit()`; character-level idempotence (implying full string idempotence for `sanitize_wat_ident`). |

Illustrative harness structure:

```rust
#[cfg(kani)]
mod kani_proofs {
    use super::*;

    const ALL_PRIM_MASK: u16 = BIT_I32
        | BIT_I64
        | BIT_F32
        | BIT_F64
        | BIT_BOOL
        | BIT_CHAR
        | BIT_UNIT
        | BIT_STR
        | BIT_BYTES
        | BIT_BYTES_BUILDER;

    fn any_prim() -> PrimType {
        match kani::any::<u8>() {
            0 => PrimType::I32,
            1 => PrimType::I64,
            2 => PrimType::F32,
            3 => PrimType::F64,
            4 => PrimType::Bool,
            5 => PrimType::Char,
            6 => PrimType::Unit,
            7 => PrimType::Str,
            8 => PrimType::Bytes,
            9 => PrimType::BytesBuilder,
            _ => {
                kani::assume(false);
                unreachable!()
            }
        }
    }

    fn any_valid_constraint() -> Constraint {
        if kani::any::<bool>() {
            Constraint::Any
        } else {
            let mask: u16 = kani::any();
            kani::assume(mask != 0 && (mask & !ALL_PRIM_MASK) == 0);
            Constraint::Prims(mask)
        }
    }

    #[kani::proof]
    fn verify_constraint_intersect_soundness() {
        let a = any_valid_constraint();
        let b = any_valid_constraint();
        let p = any_prim();
        match a.intersect(b) {
            Some(c) => assert_eq!(c.allows_prim(p), a.allows_prim(p) && b.allows_prim(p)),
            None => assert!(!(a.allows_prim(p) && b.allows_prim(p))),
        }
    }
}
```

### 3.2 UTF-8 Span Clamping & Diagnostic Formatting (`src/span.rs`)

Diagnostic formatting slices arbitrary source strings using byte spans that may originate from multi-file offset subtraction (`src/lib.rs:run_multi_source`), EOF positions, or multi-byte UTF-8 sequences. A bug here turns a compile error into a compiler panic.

| Harness | Input Domain | Proven Property |
| :--- | :--- | :--- |
| `verify_span_merge_lattice` | Arbitrary `a, b, c: Span` | Commutativity, associativity, idempotence, and containment (`merged.start <= a.start`, `merged.end >= a.end`, etc.) without overflow. |
| `verify_clamp_char_boundary` | Representative 0..=4-byte valid UTF-8 shapes (1-, 2-, 3-, and 4-byte scalars plus ASCII newlines) and arbitrary `off: usize` | Never panics; returned index `r` satisfies `r <= s.len()`, `r <= off`, `s.is_char_boundary(r)`, and `r` is the largest valid char boundary `<= min(off, s.len())`. |
| `verify_line_info_representative` | 10 representative 0..=5-byte valid UTF-8 sources (empty, single/multi-line, 2/3/4-byte UTF-8) and arbitrary `(start, end): (usize, usize)` (including `start > end`, `usize::MAX`) | `line_info` and the span-end clamping/caret logic never panic; `info.line >= 1`, `info.col >= 1`, `info.start_byte <= info.line_end <= source.len()`, both endpoints are valid UTF-8 char boundaries, and `caret_len >= 1`. |

### 3.3 Undo-Log Scope Stacks (`src/scope.rs`)

`ScopeMap<K, V>` and `ScopeSet<K>` back lexical scoping across `typecheck/`, `lower/`, and `macro_expand.rs` using a single backing hash table plus an undo log rolled back by RAII `Drop` guards. An off-by-one rollback or shadowed-key corruption silently miscompiles variable resolution.

| Harness | Input Domain | Proven Property |
| :--- | :--- | :--- |
| `verify_scope_map_refines_snapshot_stack` | Key domain `u8` in `0..4`, values `u8`, bounded nested scope operations (`depth <= 3`, `ops <= 8`) including overwrite, shadow, re-shadow within the same scope, and early-return drop | After every operation and every scope exit, `ScopeMap::get(k)` and `contains_key(k)` match a reference `Vec<[Option<u8>; 4]>` snapshot stack for all `k in 0..4`. |
| `verify_scope_map_root_clean` | Same bounded sequence returning to `depth == 0` | `depth == 0` implies `undo.is_empty()`, and root-level inserts do not grow `undo`. |
| `verify_scope_set_refines_snapshot_stack` | Key domain `u8` in `0..4`, bounded nested operations (`depth <= 3`, `ops <= 8`) | `insert` return value (`bool` newly inserted) and `contains` match a reference `Vec<[bool; 4]>` stack across all nesting levels; `depth == 0` implies `undo.is_empty()`. |

**Backing-store note (see Section 5):** `std::collections::HashMap` (`hashbrown`) and `Vec` reallocation generate large SAT formulas under CBMC. Parameterizing `ScopeMap<K, V, M = HashMap<K, V>, U = Vec<(K, Option<V>)>>` and `ScopeSet<K, S = HashSet<K>, U = Vec<K>>` over internal backing-store and undo-stack traits lets production keep default `HashMap`/`HashSet`/`Vec` with zero caller changes while `#[cfg(kani)]` verifies the exact `enter`/`insert`/`rollback`/`Drop` logic over fixed-capacity stack arrays.

### 3.4 Pattern Exhaustiveness Matrix Kernels (`src/typecheck/pattern.rs`)

`src/typecheck/pattern.rs` implements Maranget-style matrix specialization (`specialize_bool`, `specialize_tuple`, `specialize_record`, `specialize_variant`, `default_matrix`, and `find_missing_pattern`). Incorrect specialization can falsely accept non-exhaustive `match` expressions (causing runtime traps) or falsely reject exhaustive ones.

| Harness | Input Domain | Proven Property |
| :--- | :--- | :--- |
| `verify_specialize_bool_arity_and_soundness` | Bounded `Bool` pattern matrices (`rows <= 4`, `cols <= 2`) | Every output row has width `cols - 1`; never panics; a concrete `Bool` vector `(val, rest)` matches an input row iff `rest` matches a row in `specialize_bool(matrix, val)`. |
| `verify_specialize_tuple_arity` | Bounded 2-tuple pattern matrices (`rows <= 3`, `cols <= 2`) | Every output row has width `(cols - 1) + arity`; wildcard rows expand cleanly to `arity` wildcards without panic. |
| `verify_specialize_variant_soundness` | Bounded 2-variant ADT matrices (`rows <= 4`, `cols <= 2`, arity `0..=1`) | Output row width equals `(cols - 1) + arity`; concrete variant values match the original matrix iff their payloads match the specialized matrix. |
| `verify_bool_matrix_witness_soundness` | Bounded 2-column `Bool × Bool` matrices (`rows <= 4`) | If `find_missing_pattern` returns `Some(witness)`, no row of the matrix matches `witness`; if it returns `None`, every concrete `(b0, b1) ∈ {false, true}²` is matched by at least one row. |

### 3.5 Bounded Graph, Interning & Escaping Kernels (`scc.rs`, `registry.rs`, `emit_wat/types.rs`)

| Module | Harness | Input Domain | Proven Property |
| :--- | :--- | :--- | :--- |
| `src/typecheck/scc.rs` | `verify_tarjan_scc_partition_and_topo` | Arbitrary directed graphs on `N <= 4` vertices via the allocation-free `tarjan_assign_sccs_buf` core | Every vertex `0..N` appears in exactly one SCC; `u` and `v` share an SCC iff `u` reaches `v` and `v` reaches `u`; if edge `u -> v` crosses SCCs, `scc_of(v)` appears strictly before `scc_of(u)` (callees before callers); never panics. |
| `src/lower/registry.rs` | `verify_expansion_depth_bound_guard` | Bounded `TypeDepthCounter` transitions up to `MAX_TYPE_EXPANSION_DEPTH` | Depth guard always rejects recursion at `MAX_TYPE_EXPANSION_DEPTH` before arithmetic overflow or unbounded recursion, and restores depth cleanly on every exit path. |
| `src/emit_wat/types.rs` | `verify_format_wat_byte_exhaustive` | All 256 `u8` byte values via `format_wat_byte` | Never panics; output is strictly printable ASCII (`0x20..=0x7e`); raw `"` and unescaped `\` never appear; every `\xx` escape round-trips identically to the input byte. |

### 3.6 Panic & `unreachable!()` Tightening Audit

Static inspection of `src/` shows concentrated `expect`/`unreachable!` sites in `src/emit_wat/expr.rs` (9 `expect` calls in `emit_pattern`, 9 `unreachable!` arms in `emit_builtin`) and `src/lower/monomorphize.rs` (9 `unreachable!` arms). As part of RFC-85's implementation:

1. Kani harnesses will cover every pure helper extracted from these dispatchers.
2. Where an `expect` or `unreachable!` exists solely because an enum is too coarse (e.g., `target: Option<LocalId>` passed into `emit_pattern` for non-unit patterns), implementation PRs should prefer making the invariant unrepresentable in Rust types first, and use Kani to verify remaining index/numeric preconditions.

---

## 4. Harness Discipline & State-Space Budgets

Bounded model checking fails in practice when harnesses are written like unconstrained fuzz tests. All RFC-85 harnesses must follow these rules:

1. **Explicit unwind bounds:** Every harness with loops must annotate `#[kani::unwind(N)]` with the tightest sound bound (verified with Kani's unwind assertions enabled — never `--no-default-checks`).
2. **Concrete finite domains over symbolic `String`:** Prefer `u8`, small enums, or fixed-size `[u8; N]` arrays over `String`/`Vec` with symbolic lengths.
3. **Deterministic runtime budget:** Each individual harness must finish in **< 30 seconds** on standard 2–4 core CI runners, and the full `cargo kani` suite must stay under **5 minutes**.
4. **No `kani::assume(false)` vacuity bugs:** Every harness with non-trivial `kani::assume(...)` filters must include a companion reachability check or `kani::cover!` assertion ensuring the precondition set is non-empty and exercises the interesting branches (e.g., both `Some` and `None` outcomes of `Constraint::intersect`).

---

## 5. Minimal Refactoring Prerequisites for Verifiability

To keep proofs fast and avoid duplicating production logic into separate "model" functions that can drift, two minimal, behavior-preserving refactorings are permitted:

1. **`ScopeMap` / `ScopeSet` backing-store parameterization (`src/scope.rs`):**
   - Generalize `ScopeMap<K, V, M = HashMap<K, V>, U = Vec<(K, Option<V>)>>` and `ScopeSet<K, S = HashSet<K>, U = Vec<K>>` over internal `ScopeMapBacking`, `ScopeSetBacking`, and `UndoStack` traits so production code keeps default `HashMap`/`HashSet`/`Vec` behavior while `#[cfg(kani)]` harnesses instantiate fixed-capacity stack arrays for `usize` keys `0..4`.
2. **Index-based Tarjan SCC core (`src/typecheck/scc.rs`):**
   - Factor the core Tarjan algorithm into a private scratch-buffer helper `tarjan_assign_sccs_buf` called by `tarjan_sccs`. This eliminates `HashMap<String, _>` overhead inside recursion in both production and Kani proofs while ensuring Kani verifies the exact production algorithm.

Neither refactoring changes Wilo's external API, language semantics, or emitted WAT.

---

## 6. CI Integration & Developer Workflow

### 6.1 Local Verification

Contributors with Kani installed (`cargo install --locked kani-verifier && cargo kani setup`) can run:

```sh
# Run a single fast proof harness
cargo kani --harness verify_constraint_intersect_soundness

# Run all compiler kernel proofs
cargo kani
```

Contributors without Kani continue using `cargo check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` with zero changes.

### 6.2 Dedicated GitHub Actions Workflow (`.github/workflows/kani.yml`)

Because `kani-verifier` setup and CBMC solving take longer than Wilo's fast `ci.yml` check, Kani runs in a dedicated workflow `.github/workflows/kani.yml`:

- **Triggers:**
  - `pull_request` with `paths` filter covering `src/**`, `Cargo.toml`, and `.github/workflows/kani.yml`
  - `push` to `main`
  - Weekly `schedule` + `workflow_dispatch`
- **Pinning & caching:** Pin `kani-verifier` to an explicit release version (matching how `ci.yml` pins `WASMTIME_VERSION`) and cache the Kani toolchain / CBMC bundle.
- **Guardrails:** Enforce a job timeout (`timeout-minutes: 15`) and fail on any failed check, unwind assertion violation, or uncovered vacuous harness.

---

## 7. Phased Implementation Plan

| Phase | Target Modules | Deliverables |
| :---: | :--- | :--- |
| **Phase A** | `Cargo.toml`, `src/types.rs`, `src/span.rs`, `src/emit_wat/types.rs` | Add `check-cfg` lint config; prove `Constraint` lattice/defaulting, `Span` merge & UTF-8 clamping/formatting, and `format_wat_bytes`. |
| **Phase B** | `src/scope.rs` | Add `with_hasher` parameterization; prove `ScopeMap` and `ScopeSet` refinement against snapshot-stack oracles across nested scopes and early drops. |
| **Phase C** | `src/typecheck/scc.rs`, `src/typecheck/pattern.rs`, `src/lower/registry.rs` | Extract `tarjan_sccs_indexed`; prove SCC partition & topological order; prove bounded pattern specialization & witness soundness; prove expansion-depth guard safety. |
| **Phase D** | `.github/workflows/kani.yml`, `AGENTS.md` | Enable pinned Kani CI workflow, document local `cargo kani` commands, and audit remaining `unreachable!`/`expect` sites in verified kernels. |

---

## 8. Verification & Acceptance Criteria

RFC-85 moves from `Draft` to `Implemented` when all of the following hold:

1. `Cargo.toml` still has zero entries under `[dependencies]` and `[dev-dependencies]`.
2. `cargo fmt --all -- --check`, `cargo check --all-targets`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` all pass with zero warnings without Kani installed.
3. All Phase A–C proof harnesses pass under `cargo kani` with default safety checks and unwind assertions enabled, with non-vacuous `kani::cover!` checks where `kani::assume` is used.
4. `.github/workflows/kani.yml` runs green in CI within the 5-minute suite budget.
5. `.agents/skills/sync-rfc-status/scripts/check_rfcs.sh` reports zero mismatches.

---

## 9. Risks, Limitations, and Future Work

- **Boundedness caveat:** Kani proves properties up to chosen bounds (`N <= 4`, `ops <= 8`, `len <= 8`). While small-scope hypotheses hold strongly for data-structure and algebraic bugs, unbounded correctness proofs (e.g., full HM soundness or RFC-10 uniqueness aliasing soundness) remain the domain of Stage 3 deductive tools (**Verus**, **Creusot**, or **Lean 4**).
- **Kani toolchain drift:** Kani tracks specific nightly Rust toolchains internally; pinning the Kani release in `.github/workflows/kani.yml` and keeping `#[cfg(kani)]` isolated from `ci.yml` prevents upstream Kani churn from blocking normal compiler development.
- **Complementary Stage 1 (Fuzzing):** A companion RFC or tooling addition for grammar-aware fuzzing (`cargo-fuzz` in a separate non-root workspace) paired with `wasmtime` WasmGC validation remains recommended to cover full-pipeline interactions (`macro_expand` → `parser` → `typecheck` → `lower` → `emit_wat`) beyond Kani's bounded kernel scope.
