# The Wilo Programming Language

This is the main source code repository for [Wilo](https://github.com/handrake/wilo). It contains the compiler, design RFCs, examples, and test suite.

Wilo is a statically typed, purely immutable, Clojure-style functional programming language written in zero-dependency Rust that compiles directly to standalone **WebAssembly Text Format (`.wat`)** targeting **WasmGC** and **`tail-call`**.

## Why Wilo?

- **Statically typed, Lisp syntax:** Constrained Rank-1 Hindley-Milner type inference (`Num`, `Int`, `Float`, `Ord`, `Eq`, `Hash`) with optional `^Type` / `-> Type` annotations and exhaustive pattern matching.
- **Zero boxing on WasmGC:** Polymorphism is compiled via full monomorphization from `main`. Closures, tuples, records, and recursive ADTs live unboxed on the WasmGC heap (`rec`, `sub`, `struct`, `br_on_cast`) with zero-sized `unit` (`nil`) elided and proper tail calls (`return_call` / `return_call_ref`).
- **Small, self-contained compiler:** Implemented in `std`-only Rust with no third-party crates, no LLVM, and no heavy SSA IR—emitting human-readable `.wat` directly.

## Quick Start

Here is a small Wilo program ([`examples/list.wilo`](examples/list.wilo)) using generic recursive ADTs, records, tuples, closures, and tail-recursive pattern matching:

```clojure
(deftype List [a]
  (Nil)
  (Cons a (List a)))

(defrecord Pair [a b] [^a first ^b second])

(defn sum-acc [xs acc]
  (match xs
    [(Nil) acc]
    [(Cons h t) (sum-acc t (+ acc h))]))

(defn map-list [f xs]
  (match xs
    [(Nil) (Nil)]
    [(Cons h t) (Cons (f h) (map-list f t))]))

(defn main []
  (let [xs (Cons 1 (Cons 2 (Cons 3 (Nil))))
        ys (map-list (fn [x] (* x 10)) xs)
        p (Pair (sum-acc ys 0) (tuple \O \K))]
    (if (= (get p first) 60)
      (do
        (print-char (get (get p second) 0))
        (print-char (get (get p second) 1))
        (print-char \newline))
      nil)))
```

Compile and run it directly via `wasmtime`:

```sh
cargo run -- run examples/list.wilo
```

Or emit standalone `.wat` and inspect/run it manually:

```sh
cargo run -- build examples/hello.wilo -o hello.wat
wasmtime run -W gc=y,function-references=y,tail-call=y hello.wat
```

## Building from Source

### Dependencies

Make sure you have installed:

- [Rust](https://www.rust-lang.org/tools/install) (`rustc` and `cargo`; the compiler itself has zero external crate dependencies)
- [`wasmtime`](https://wasmtime.dev/) (optional for compilation; required for `wilo run` and end-to-end runtime tests, e.g. `brew install wasmtime`)

### Building and Testing

1. Clone the repository:

   ```sh
   git clone https://github.com/handrake/wilo.git
   cd wilo
   ```

2. Build the compiler:

   ```sh
   cargo build
   ```

3. Run the test suite:

   ```sh
   cargo test
   ```

   When `wasmtime` is available on `PATH`, `cargo test` automatically validates and executes every generated `.wat` fixture with `-W gc=y,function-references=y,tail-call=y`.

## Compiler Architecture

Wilo compiles source files through a direct, lightweight pipeline:

```text
Source (.wilo)
  -> src/lexer.rs         Tokenization with source spans
  -> src/sexpr.rs         Token stream -> spanned SExpr tree (+ pretty-printer)
  -> src/macro_expand.rs  Compile-time hygienic macro expansion (`defmacro`, `splice`)
  -> src/parser.rs        Clojure-style S-expression AST parser
  -> src/typecheck/       Constrained Rank-1 HM inference, SCCs, match exhaustiveness
  -> src/lower/           Monomorphization, recursive GC type interning, closure lifting
  -> src/emit_wat/        Direct WasmGC + tail-call WAT emission with WASI Preview 1 shim
```

### Repository Layout

- [`src/`](src/) — Compiler library (`lib.rs`) and CLI (`main.rs`)
- [`std/`](std/) — Pure-Wilo standard library modules (`option.wilo`, `result.wilo`, `vec.wilo`, `ordmap.wilo`, `hashmap.wilo`), passed alongside user files (e.g. `wilo run std/option.wilo std/vec.wilo examples/vec.wilo`)
- [`docs/rfcs/`](docs/rfcs/) — Language and compiler architecture RFCs
- [`examples/`](examples/) — Runnable `.wilo` example programs
- [`bench/`](bench/) — WasmGC benchmark suite and Python runner (`bench/bench.py`)
- [`tests/`](tests/) — End-to-end compiler, diagnostic, and `wasmtime` execution tests
- [`AGENTS.md`](AGENTS.md) — Architectural invariants and contributor/agent guidelines

## RFCs & Roadmap

Major language and compiler changes are specified in `docs/rfcs/` prior to implementation:

- [RFC-1: Core Language & WasmGC Compiler Architecture](docs/rfcs/rfc-1.md) — Implemented
- [RFC-2: Compound Data (Tuples, Records, ADTs) & Pattern Matching](docs/rfcs/rfc-2.md) — Implemented
- [RFC-3: Local Recursion (`letrec`), UTF-8 Strings (`str`), and Immutable Arrays (`(array T)`)](docs/rfcs/rfc-3.md) — Implemented
- [RFC-4: Compile-Time Hygienic Macro Expansion (`defmacro`)](docs/rfcs/rfc-4.md) — Implemented
- [RFC-5: Numeric Conversions, Wasm-Native Math, and Integer Bitwise Operations](docs/rfcs/rfc-5.md) — Implemented
- [RFC-6: Persistent Vector (`std/vec.wilo`), `Option` (`std/option.wilo`), and `unreachable`](docs/rfcs/rfc-6.md) — Implemented
- [RFC-7: `Result` (`std/result.wilo`) and Persistent `OrdMap` (`std/ordmap.wilo`)](docs/rfcs/rfc-7.md) — Implemented
- [RFC-8: `bytes` and Freeze-on-Exit `bytes-builder`](docs/rfcs/rfc-8.md) — Implemented
- [RFC-9: Minimal WASI Preview 1 File I/O (`fs--*` & `std/fs.wilo`)](docs/rfcs/rfc-9.md) — Draft
- [RFC-10: Minimal Uniqueness Types for Pure In-Place Updates (Exploratory)](docs/rfcs/rfc-10.md) — Draft
- [RFC-11: Built-in `Hash` Constraint, Array Insert/Remove, and Persistent HAMT `HashMap` (`std/hashmap.wilo`)](docs/rfcs/rfc-11.md) — Implemented

### Formal Verification Roadmap — Phase 2: Automated Verification Engine (VCGen, SMT, BMC & Modularity) (RFC-19 – RFC-28)
- [RFC-19: Verification Core IR (`VerifyIR`) and Weakest-Precondition VC Generator (`src/verify/vcgen.rs`)](docs/rfcs/rfc-19.md) — Draft
- [RFC-20: Zero-Dependency SMT-LIB2 Emitter and External Solver Driver (`z3` / `cvc5`)](docs/rfcs/rfc-20.md) — Draft
- [RFC-21: SMT Theories for Primitives, Fixed-Width Arithmetic, Bitvectors, and IEEE-754 Floats](docs/rfcs/rfc-21.md) — Draft
- [RFC-22: SMT Encoding of Algebraic Data Types, Records, Tuples, and Exhaustive Pattern Matching](docs/rfcs/rfc-22.md) — Draft
- [RFC-23: SMT Encoding of Immutable Arrays (`(array T)`), `str`, and `bytes`](docs/rfcs/rfc-23.md) — Draft
- [RFC-24: Counterexample Extraction, Value Reconstruction, and Source-Mapped Diagnostics](docs/rfcs/rfc-24.md) — Draft
- [RFC-25: Bounded Model Checking (`--bmc`) and Counterexample-to-Wasmtime Regression Test Synthesis](docs/rfcs/rfc-25.md) — Draft
- [RFC-26: Incremental Verification Caching, Parallel Solving, and Recursive Fuel Control](docs/rfcs/rfc-26.md) — Draft
- [RFC-27: Modular Polymorphic Verification and Built-in Constraint Axioms (`Eq`, `Ord`, `Hash`, `Num`)](docs/rfcs/rfc-27.md) — Draft
- [RFC-28: Separate Multi-File Verification Summaries (`.wilo.vsum`) and Macro Span Fidelity](docs/rfcs/rfc-28.md) — Draft

## Contributing

See [AGENTS.md](AGENTS.md) for architectural invariants, verification commands, and commit conventions (feature branches and Conventional Commits). Issues and pull requests are welcome on [GitHub](https://github.com/handrake/wilo).

## License & Acknowledgments

Wilo is licensed under the [MIT License](LICENSE).

The benchmark suite architecture, runner design (`bench/bench.py`), delimited in-guest reporting protocol (`bench/bench_support.wilo`), and several benchmark workloads under [`bench/`](bench/) are inspired by the [Luau](https://github.com/luau-lang/luau) programming language project (MIT License).
