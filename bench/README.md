# Wilo Benchmark Suite

A Luau-inspired benchmark harness (`bench/bench.py` + `bench/bench_support.wilo`) for measuring Wilo's WasmGC runtime performance, compile time, and emitted `.wat` size.

## Architecture

1. **Separated compile & run phases:** Each benchmark is compiled with `wilo build bench/bench_support.wilo <bench.wilo> -o <out.wat>`, AOT-precompiled via `wasmtime compile -W gc=y,function-references=y,tail-call=y` into `.cwasm`, and executed with `wasmtime run --allow-precompiled`. This keeps compiler and Cranelift JIT startup time out of runtime measurements.
2. **In-guest timing (`bench/bench_support.wilo`):** Runs warmup iterations followed by `runs` measured iterations using Wilo's monotonic `clock-ns` built-in, printing exact nanosecond timings in delimited `|><|name|><|ns1|><|ns2||_||` format.
3. **Zero-dependency Python runner (`bench/bench.py`):** Uses only the Python 3 standard library—trims the slowest `drop-slowest` outlier runs (default `4`), computes mean, 95% Student's-t confidence intervals, median, and min, and supports JSON baseline diffs and side-by-side binary comparisons.

## Layout

- `bench/tests/` — Classic Shootout & algorithmic workloads (`ack`, `binary_trees`, `fixpoint_fact`, `mandel`, `n_body`, `queen`, `spectral_norm`, `tictactoe`, `xxh64`)
- `bench/gc/` — WasmGC allocation and collection stress tests (`tree_pruning`)
- `bench/micro_tests/` — Targeted WasmGC & Wilo microbenchmarks (`tail_call_loop`, `closure_capture`, `adt_match_dispatch`, `str_ops`, `array_ops`, `vec_ops`, `ordmap_ops`, `bytes_page`, `hashmap_ops`)

## Usage

Run the full suite (automatically runs `cargo build --release` first):

```sh
python3 bench/bench.py
```

Run a single category or regex filter:

```sh
python3 bench/bench.py --folder tests
python3 bench/bench.py --filter "binary|queen"
```

Save a JSON baseline before making compiler changes, then compare after:

```sh
python3 bench/bench.py --output /tmp/baseline.json
# ... make compiler changes ...
python3 bench/bench.py --baseline /tmp/baseline.json
```

Compare two `wilo` binaries directly:

```sh
python3 bench/bench.py --wilo ./wilo-new --compare ./wilo-old
```

Fast CI smoke check (verifies all benchmarks compile, precompile, and pass assertions):

```sh
python3 bench/bench.py --smoke --wilo target/debug/wilo
```

## Adding a Benchmark

Create a `.wilo` file under `bench/tests/`, `bench/gc/`, or `bench/micro_tests/` that calls `(bench-run "<category>/<name>" (fn [] ...))` inside `main` and checks its result with `(assert ...)` so optimizations cannot silently change behavior or eliminate work:

```clojure
(defn main []
  (bench-run "tests/my_bench"
    (fn []
      (assert (= (+ 2 2) 4)))))
```

## Acknowledgments & License

The benchmark harness (`bench/bench.py`, `bench/bench_support.wilo` delimited output format, outlier trimming, and directory layout) and several workloads (`ack`, `binary_trees`, `fixpoint_fact`, `queen`, `tictactoe`, `tree_pruning`) are inspired by the [Luau](https://github.com/luau-lang/luau) benchmark suite (`bench/`, MIT License) and [The Computer Language Benchmarks Game](https://benchmarksgame-team.pages.debian.net/benchmarksgame/).

Licensed under the [MIT License](../LICENSE).
