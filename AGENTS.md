# AGENTS.md — Wilo Development Guidelines

## Project Overview

**Wilo** is a statically typed, purely immutable, Clojure-style functional language written in Rust that compiles directly to standalone **WebAssembly Text Format (`.wat`)** targeting **WasmGC** and the **`tail-call`** proposal, executed via `wasmtime`.

Design decisions are documented in `docs/rfcs/` (starting with `docs/rfcs/rfc-1.md`). Write or update an RFC before introducing major language or architecture changes. When an RFC implementation is completed, use the `sync-rfc-status` skill (`.agents/skills/sync-rfc-status/SKILL.md`) to update its `- **Status:**` header (`Draft` → `Implemented`) and keep `README.md` in sync.

## Architectural Invariants

- **Zero external Rust dependencies:** The compiler (`Cargo.toml`) must stay `std`-only. Do not add third-party crates (no LLVM, `wasm-encoder`, `wasmtime` crate, parser generators, etc.) unless explicitly approved.
- **Direct WAT emission, no heavy IR:** Preserve the lightweight pipeline:
  `src/lexer.rs` → `src/parser.rs` → `src/typecheck/` → `src/lower/` → `src/emit_wat/`
- **WasmGC from day one (no linear-memory heap):** All heap objects (closures, future compound types) live on the WasmGC heap. Linear memory is strictly a 1-page scratch buffer exported as `(memory (export "memory") 1)` for WASI Preview 1 `fd_write` I/O.
- **No boxing:** Polymorphism is compiled via full monomorphization starting from `main`.
- **Constrained Rank-1 Hindley-Milner:** Built-in constraints (`Num`, `Int`, `Float`, `Ord`, `Eq`) with numeric defaulting (`Int`/`Num` → `i64`, `Float` → `f64`) at monomorphization time. Top-level `defn`s use SCC-ordered mutual recursion without polymorphic recursion.
- **Elided zero-sized `unit` (`nil`):** Omit `unit` from Wasm params, results, and closure fields while preserving side-effect evaluation order.
- **Unboxed closure subtyping:**
  - Each concrete closure signature emits a `rec` group with `(type $clo_N (sub (struct (field $code (ref $fn_N)))))` and `(type $fn_N ...)`.
  - Concrete lambdas emit `(sub final $clo_N ...)` with unboxed capture fields.
  - Every closure body function **must** declare `(type $fn_N)` explicitly (required for WasmGC iso-recursive type equivalence) and be listed in `(elem declare func ...)`.
  - Closure-typed locals use `(ref null $clo_N)` + `ref.as_non_null` on read for universal WasmGC validation.
- **Proper tail calls:** Emit `return_call` (direct) and `return_call_ref` (closure) for calls in tail position (`defn`/`fn` body, last expr of `let`/`do`, both branches of `if`).

## Verification

- Keep `cargo check` and `cargo test` passing with zero warnings.
- Standalone `.wat` output is validated and run with:
  ```sh
  wasmtime run -W gc=y,function-references=y,tail-call=y <file.wat>
  ```
- Integration tests in `tests/` automatically execute generated `.wat` when `wasmtime` is installed on `PATH`.
- Core compiler kernels include zero-dependency `#[cfg(kani)]` bounded model checking proofs (RFC-85). When `cargo-kani` is installed, run all proofs locally with:
  ```sh
  cargo kani
  ```
  Or verify a single harness with `cargo kani --harness <name>`. Standard `cargo check`, `cargo clippy`, and `cargo test` work identically without Kani installed.

## Git Workflow & Commits

- **Use isolated `git worktree`s:** Perform edits, builds, tests, and commits in a dedicated `git worktree` branched from `origin/main` (e.g., `/tmp/wilo-<task>`) rather than modifying the primary checkout's working tree or switching its `HEAD`, so parallel agents never collide. Remove temporary worktrees (`git worktree remove`) after pushing.
- Prefer feature branches (e.g., `feature/...`) for new milestones and RFC implementations.
- **Pull request reviews:** Use the `review-pr` skill (`.agents/skills/review-pr/SKILL.md`) to review PRs and post severity-tagged GitHub reviews.
- **Semantic commit messages (Conventional Commits):** Prefix every commit subject with a type (and optional scope):
  - `feat:` — new language or compiler feature (e.g. `feat(typecheck): add match exhaustiveness checker`)
  - `fix:` — bug fix
  - `test:` — adding or updating tests
  - `docs:` — RFCs, `AGENTS.md`, README, comments
  - `refactor:` — code restructuring with no behavior change
  - `chore:` — tooling, config, maintenance
- **Required commit trailer:** Always end every git commit message with a blank line followed by:

  ```text
  Co-Authored-By: Antigravity <noreply@google.com>
  ```
