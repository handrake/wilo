# RFC-25: Bounded Model Checking (`--bmc`) and Counterexample-to-Wasmtime Regression Test Synthesis

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-19 (`docs/rfcs/rfc-19.md`), RFC-20 (`docs/rfcs/rfc-20.md`), RFC-24 (`docs/rfcs/rfc-24.md`)
- **Target:** Push-button bounded unrolling verifier (`src/verify/bmc.rs`, `wilo verify --bmc`) and standalone runnable `.wilo` counterexample synthesis (`--emit-repro`)

---

## 1. Summary

Full modular deductive verification (RFC-19) proves properties for *all* inputs and arbitrary recursion depths, which sometimes requires writing explicit `requires`/`ensures` contracts on recursive helpers or termination measures (`^total`). During everyday development—or when onboarding an existing Wilo codebase with **zero** annotations—developers also want an effortless, push-button bug finder that immediately discovers out-of-bounds accesses, division by zero, integer overflow, UTF-8 slicing traps, and assertion failures.

RFC-25 introduces two tightly coupled capabilities in `src/verify/bmc.rs`:
1. **Bounded Model Checking (`wilo verify --bmc [depth]`):** Symbolically unrolls recursive `defn` and `letrec` calls up to bound `k` (default `k = 5`), inlining callees directly without requiring intermediate contracts, loop invariants, or termination proofs. Any counterexample found within bound `k` is a **100% genuine bug** (zero false positives for concrete monomorphic calls!).
2. **Counterexample-to-Wasmtime Regression Test Synthesis (`--emit-repro <path>`):** Takes any concrete counterexample reconstructed by RFC-24 (from either standard deductive verification or `--bmc`), synthesizes a standalone runnable `.wilo` file invoking the target function with the counterexample arguments, and optionally compiles and executes it under `wasmtime` (`--check-repro`) to confirm the live runtime trap or assertion failure!

### Goals
- Require **zero annotations** (`requires`/`ensures`/`^total`) to find real runtime traps in recursive Wilo functions.
- Eliminate false positives for bounded paths by using exact function bodies instead of over-approximate callee summaries.
- Guarantee termination of BMC unrolling via a strict depth budget `k` per recursive call chain.
- Synthesize clean, self-contained `.wilo` regression tests via `--emit-repro <path>` that compile with `wilo build` and reproduce the bug in `wasmtime`.

### Non-Goals
- Proving full unbounded correctness via `--bmc` (if no bug exists within depth `k`, BMC reports `bounded-ok (depth k)`, explicitly distinguishing it from an unbounded proof).
- Synthesizing concrete inputs for uninstantiated polymorphic type parameters (handled by instantiating defaulted concrete types such as `i64` for `Int`/`Ord`/`Hash` or emitting a comment when abstract).

---

## 2. Bounded Symbolic Unrolling (`src/verify/bmc.rs`)

### 2.1 Unrolling Semantics

Given a target function `f` and bound `k` (`--bmc k`, default `5`):

```rust
pub struct BmcConfig {
    pub max_depth: usize,       // default: 5
    pub unwind_assert: bool,    // default: false (if true, warns/checks if bound k is reachable)
}
```

`bmc::unroll_verify_ir(prog: &VerifyProgram, target: &str, cfg: &BmcConfig) -> VerifyDefn`:
1. **Non-recursive calls `g(args)`:** Inline `g`'s `VerifyIR` body directly (freshly alpha-renaming all `VarId`s) up to an inline budget, keeping `g`'s internal `VExpr::Check` safety obligations intact!
2. **Recursive / mutually recursive calls (`defn` in same SCC or `letrec`):**
   - Track the current recursion depth `d` on the call stack.
   - If `d < max_depth`: inline the callee body with `d + 1`.
   - If `d == max_depth`: prune the path with `VExpr::Assume { cond: Formula::Bool(false), rest: ... }` (meaning: "do not explore executions deeper than `k`"; if `--bmc-unwind-assert` is set, emit a warning `VcKind::Unreachable` if depth `k` is reachable).
3. **Skip callee preconditions when inlining:** Because the callee's actual body is inlined, safety bugs inside the callee (e.g., an `ArrayBounds` check 3 recursive steps deep) are checked directly against the caller's actual path conditions—no manual helper contracts needed.
4. **Emit VCs via RFC-19 `vcgen`:** The unrolled, recursion-free `VerifyDefn` feeds directly into the exact same `vcgen.rs` → `smt/emit.rs` → `smt/solver.rs` → `smt/model.rs` pipeline!

### 2.2 Soundness of Bug Reports vs Bounded Verification Verdict

- If the solver returns `Sat(model)` on an unrolled VC, the path has length `<= k` and never hits a pruned cutoff—so the counterexample is an **exact, realizable execution trace** (modulo `--fp-mode abstract` or impure external WASI calls).
- If all obligations return `Unsat`, `wilo verify --bmc k` prints:
  ```text
  bmc-ok  find-idx (4 obligations, depth <= 5, 29ms)
  note: bounded check passed up to recursion depth 5 (not an unbounded proof)
  ```
  and exits `0` (distinguishing `bmc-ok` from deductive `ok` in both human and `--json` output).

---

## 3. Counterexample-to-Wasmtime Synthesis (`--emit-repro`)

When `wilo verify` (either deductive or `--bmc`) finds a `VerificationFailure` whose parameter `WiloValue`s (RFC-24) are all concrete, `--emit-repro <path>` generates a standalone `.wilo` test file:

### 3.1 Value Serialization to Wilo Source

| `WiloValue` | Emitted Wilo Expression |
| :--- | :--- |
| `I32(n)` / `I64(n)` | `42i32`, `-9223372036854775808` (or `(- -9223372036854775807 1)` for `i64::MIN` literal safety) |
| `F32(x)` / `F64(x)` | `1.5`, `(/ 0.0 0.0)` for `NaN`, `(/ 1.0 0.0)` for `+inf`, `(/ -1.0 0.0)` for `-inf` |
| `Bool(b)` / `Char(c)` / `Unit` | `true`, `#\a`, `nil` |
| `Str(s)` | `"escaped utf-8"` |
| `Bytes(bs)` | `(let [b (bytes-builder-with-capacity N)] (bytes-builder-push b ...) (bytes-builder-freeze b))` |
| `Array { elems, len, truncated: false }` | `(array e0 e1 ...)` (or `(array-make len nil)` for unit arrays) |
| `Array { len, truncated: true, .. }` | `(array-make len default_elem)` with explicit `(array-set ...)` patches for known indices |
| `Tuple` / `Record` / `Variant` | `(tuple ...)`, `(RecordName f1 f2 ...)`, `(VariantName a1 a2 ...)` |

### 3.2 Generated Repro File & Live `wasmtime` Confirmation

```clojure
;; Auto-generated by `wilo verify --emit-repro`
;; Failure: ArrayBounds at search.wilo:15:17 in `binary-search`
;; Run with: wilo run std/option.wilo search.wilo repro_binary_search.wilo

(defn main []
  (let [xs (array 10 20)
        lo 2
        hi 2]
    ;; Expected to trap (ArrayBounds) or fail postcondition assertion:
    (let [res (binary-search xs lo hi)]
      (println "UNEXPECTED_PASS"))))
```

For `VcKind::Postcondition` failures (where the function returns normally instead of trapping), `--emit-repro` also emits the negated `ensures` expression as `(assert <ensures_body>)` inside `main` (when the `ensures` clause is executable without quantifiers/ghosts), so `wasmtime` exits non-zero on the failed assertion!

When `--check-repro` is additionally passed (and `wasmtime` is on `PATH`), `wilo verify` compiles the original library files (excluding any original `main` definition) together with the synthesized repro `main`, runs `wasmtime`, and reports:
```text
repro confirmed in wasmtime: wasm trap: wasm `unreachable` instruction executed
wrote regression test to repro_binary_search.wilo
```

---

## 4. Alternatives Considered & Compiler Module Impacts

### 4.1 Alternatives Considered
1. **Dynamic fuzzing / property-based testing instead of BMC:**
   - Random fuzzing misses narrow edge-case bugs (e.g., `a == i64::MIN && b == -1`, exact hash collisions, or `i = len` at recursion depth 4). Symbolic BMC explores all inputs up to depth `k` exhaustively via SMT.
2. **Executing the counterexample via an internal Rust interpreter:**
   - Maintaining a second Wilo interpreter in Rust duplicates WebAssembly semantics and risks drift. Compiling the synthesized `.wilo` repro through Wilo's actual compiler pipeline into `wasmtime` guarantees the reproduced trap is 100% genuine and simultaneously produces a commit-ready regression test.

### 4.2 Compiler Module Impacts
- `src/verify/bmc.rs`: Implements `BmcConfig`, `unroll_verify_ir`, recursive call-stack depth tracking (for both `defn` SCCs and `letrec`), and `emit_repro_file` / `check_repro_with_wasmtime`.
- `src/main.rs`: Adds `--bmc [depth]`, `--bmc-unwind-assert`, `--emit-repro <path>`, and `--check-repro` flags to `wilo verify`.

---

## 5. End-to-End Example

A buggy recursive binary search with **zero** contracts:

```clojure
(defn find-idx [^{array i64} xs ^i64 target ^i64 lo ^i64 hi] -> i64
  (if (> lo hi)
    -1
    (let [mid (/ (+ lo hi) 2)
          v (array-get xs mid)]       ;; Bug: `hi` may be `>= (array-len xs)`!
      (if (= v target)
        mid
        (if (< v target)
          (find-idx xs target (+ mid 1) hi)
          (find-idx xs target lo (- mid 1)))))))
```

Running:
```sh
wilo verify --bmc 4 --emit-repro repro.wilo search.wilo
```
Unrolls `find-idx` to depth 4, discovers `xs = (array 0)`, `target = 1`, `lo = 0`, `hi = 1` (depth 1 recurses to `lo = 1, hi = 1`, then traps at `(array-get xs 1)`!), and writes `repro.wilo` which immediately traps in `wasmtime`.

---

## 6. Verification Strategy

1. **Unrolling unit tests (`src/verify/bmc.rs`):**
   - Verifies direct recursion, mutual recursion (even/odd), and `letrec` unroll to exact depth `k` and terminate cleanly even on non-terminating functions (`(defn inf [x] (inf (+ x 1)))`).
2. **Bug-finding integration tests (`tests/verify_bmc.rs`):**
   - Detects depth-0, depth-2, and depth-4 bugs (`ArrayBounds`, `DivByZero`, `IntOverflow`, `Assert`) with zero annotations.
   - Verifies safe bounded functions report `bmc-ok`.
3. **End-to-end `--emit-repro` → `wasmtime` tests:**
   - Synthesizes repro files for primitives, `NaN` floats, records, ADTs, arrays, `str`, and `bytes`, compiles them via `wilo::compile_sources_to_wat`, runs them in `wasmtime`, and asserts the expected trap / assertion failure reproduces deterministically.
