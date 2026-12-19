# RFC-26: Incremental Verification Caching, Parallel Solving, and Recursive Fuel Control

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-19 (`docs/rfcs/rfc-19.md`), RFC-20 (`docs/rfcs/rfc-20.md`)
- **Target:** Zero-dependency SHA-256 verification cache, `std::thread` parallel solver pool, recursive `defspec` fuel encoding, and CI `--json` reporting (`src/verify/cache.rs`)

---

## 1. Summary

Formal verification only becomes part of a developer's edit-save loop when re-running `wilo verify` after editing one function takes milliseconds instead of re-proving the entire program, and when recursive specifications never send the SMT solver into infinite quantifier unrolling loops.

RFC-26 addresses verification performance, determinism, and CI ergonomics in `src/verify/cache.rs` (and fuel integration in `src/verify/smt/emit.rs`), while preserving Wilo's strict zero-external-dependencies rule:
1. **Deterministic Content-Addressed Caching (`--cache-dir`, `--no-cache`):** Implements a ~100-line `std`-only **SHA-256** digest over each normalized `.smt2` query + solver backend + solver version + solver options (`rlimit`, `fp-mode`, `fuel`). Unchanged obligations return cached `Verified` results in `< 1ms` without spawning `z3`/`cvc5`.
2. **Parallel Per-VC Solving (`--jobs N`):** Dispatches cache-missed `VcObligation`s across a bounded `std::thread` worker pool (default: `std::thread::available_parallelism()`), scaling linearly across multi-core machines because every VC is an isolated SMT query.
3. **Recursive Fuel Encoding (`--fuel K`, default `2`):** Prevents solver divergence on recursive `defspec` functions (such as `list-len`, `bst-contains?`, `tree-height`) by threading an explicit Peano `WiloFuel` datatype parameter that bounds automatic unfolding to `K` steps.
4. **Machine-Readable CI Reporting (`--json`):** Emits a stable, zero-dependency JSON summary containing per-function/per-obligation verdicts, cache hits, timings, and structured counterexamples.

### Goals
- Keep `Cargo.toml` 100% `std`-only (pure-Rust SHA-256, `std::thread`, hand-written JSON serializer).
- Make incremental `wilo verify` on an unchanged project complete in `< 20ms` even for hundreds of obligations.
- Never cache stale results when solver versions, options, contracts, or helper `defspec` bodies change.
- Eliminate the #1 cause of SMT `unknown`/timeout on recursive specifications via explicit fuel control (`--fuel K`).
- Guarantee deterministic output ordering regardless of `--jobs` thread completion order.

### Non-Goals
- Distributed remote build/verification caches (cache files are plain atomic filesystem artifacts compatible with CI directory caching like GitHub Actions `actions/cache`).
- Caching `Sat` or `Timeout` failures permanently (only `Unsat` proofs are cached; failures are always re-checked so edits or increased `--timeout` immediately reflect).

---

## 2. Content-Addressed Verification Cache (`src/verify/cache.rs`)

### 2.1 Cache Key Construction (Pure-Rust SHA-256)

Every `VcObligation` produces a deterministic, span-stripped canonical SMT-LIB2 script (RFC-20 strips source file paths and line-number comments before hashing so moving a function up/down by 5 lines or editing comments does **not** invalidate its proof!).

The cache key is `SHA-256` over:
1. Cache format version tag (`"wilo-vcache-v1\0"`).
2. Compiler verification engine version (`env!("CARGO_PKG_VERSION")`).
3. Solver kind (`z3` | `cvc5`) and exact version string from `solver --version` (queried once per `wilo verify` invocation).
4. Relevant solver options (`rlimit`, `fp_mode`, `int_mode`, `fuel`).
5. The canonicalized SMT-LIB2 query bytes.

```rust
pub struct CacheKey(pub [u8; 32]); // 64 lowercase hex chars

pub struct CacheEntry {
    pub verdict: CachedVerdict, // Currently `Verified` only
    pub solve_ms: u64,
}
```

### 2.2 Storage Layout & Atomic Writes

- Default directory: `.wilo-cache/verify/` (override via `--cache-dir <path>` or `WILO_CACHE_DIR`; disable via `--no-cache`).
- Sharded two-level path: `<cache-dir>/<hex[0..2]>/<hex>.ok` containing a tiny plain-text metadata record (`v1\nverified\n<solve_ms>\n`).
- Atomic writes via write-to-temp (`<hex>.tmp.<pid>.<tid>`) + `std::fs::rename` so concurrent `--jobs` workers or parallel CI jobs never corrupt a cache entry.
- **Why only cache `Unsat`?** A `Timeout` may succeed when `--timeout` increases or system load drops, and a `Sat` counterexample should always re-report fresh line numbers and models. Caching `Unsat` is sound and handles 99% of incremental workloads.

---

## 3. Parallel Solver Pool (`--jobs N`)

Because `vcgen` (RFC-19) produces independent `VcObligation`s and `solver.rs` (RFC-20) runs isolated solver subprocesses, parallel solving is embarrassingly parallel with zero shared mutable solver state:

1. Determine `jobs = cli.jobs.unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1))`.
2. Partition obligations into cache hits (resolved immediately) and cache misses.
3. Dispatch cache misses via `std::thread::scope` with an atomic work-stealing index (`AtomicUsize`) across `min(jobs, misses.len())` worker threads.
4. Collect results into a pre-allocated slot vector indexed by original obligation index so stdout diagnostics and `--json` output are **always deterministically ordered** by `(fn_order, obligation_index)`.
5. Optionally support `--fail-fast` to set an `AtomicBool` cancel flag once the first `Sat` failure is discovered.

---

## 4. Recursive `defspec` Fuel Encoding (`--fuel K`)

Recursive `defspec` functions (e.g., `(defspec list-len [xs] (match xs [(Nil) 0] [(Cons _ tl) (+ 1 (list-len tl))]))`) cannot be emitted directly as unguarded `(assert (forall ((xs List)) (= (list-len xs) ...)))` axioms: E-matching solvers instantiate `list-len` on `tl`, then `tl.tl`, ad infinitum until hitting `rlimit`.

Following the Dafny/F*/Verus fuel technique, `src/verify/smt/emit.rs` encodes recursive `defspec`s using a unary fuel datatype:

```smt2
(declare-datatypes ((WiloFuel 0))
  (((wilo_fuel_zero)
    (wilo_fuel_succ (wilo_fuel_prev WiloFuel)))))

(declare-fun wilo_spec_list_m_len (WiloFuel WiloADT_List) Int)

;; Unfolding axiom ONLY fires when fuel is `wilo_fuel_succ(f)`!
(assert (forall ((f WiloFuel) (xs WiloADT_List))
  (! (= (wilo_spec_list_m_len (wilo_fuel_succ f) xs)
        (ite ((_ is wilo_ctor_List_Nil) xs)
          0
          (+ 1 (wilo_spec_list_m_len f (wilo_sel_List_Cons_1 xs)))))
     :pattern ((wilo_spec_list_m_len (wilo_fuel_succ f) xs)))))

;; Public wrapper applies `--fuel K` (default K = 2: `(wilo_fuel_succ (wilo_fuel_succ wilo_fuel_zero))`)
(define-fun wilo_list_m_len ((xs WiloADT_List)) Int
  (wilo_spec_list_m_len (wilo_fuel_succ (wilo_fuel_succ wilo_fuel_zero)) xs))
```

- Every recursive unfolding strictly decreases `WiloFuel` by one `wilo_fuel_succ`, **mathematically guaranteeing** at most `K` automatic unfoldings per top-level spec call.
- Non-recursive `defspec`s do not use fuel and are emitted directly as `define-fun`.
- Users can tune `--fuel K` globally (default `2`) or per-function via `(fuel K)` when a proof needs deeper unfolding (e.g., verifying 3-level AVL rotation in `std/ordmap.wilo`).

---

## 5. Machine-Readable `--json` Output

```json
{
  "schema_version": 1,
  "solver": { "kind": "z3", "version": "4.13.0", "rlimit": 1000000, "fuel": 2 },
  "summary": { "total": 12, "verified": 11, "cached": 9, "failed": 1, "unknown": 0, "timeout": 0, "elapsed_ms": 48 },
  "obligations": [
    {
      "id": "binary-search#1:ArrayBounds",
      "function": "binary-search",
      "kind": "ArrayBounds",
      "file": "search.wilo",
      "line": 15,
      "col": 17,
      "status": "failed",
      "cached": false,
      "elapsed_ms": 19,
      "counterexample": { "xs": "(array 10 20)", "lo": "2", "hi": "2" }
    }
  ]
}
```

String escaping (`\"`, `\\`, `\n`, `\r`, `\t`, control chars) is handled in a ~40-line `std`-only JSON writer—no `serde` dependency required.

---

## 6. Alternatives Considered & Compiler Module Impacts

### 6.1 Alternatives Considered
1. **Caching by source-file hash instead of per-obligation SMT query hash:**
   - File-level hashing invalidates every function in a file when a single helper or comment changes. Hashing the canonical span-stripped SMT-LIB2 query achieves exact fine-grained invalidation with zero false cache hits.
2. **Pulling in `sha2`, `rayon`, and `serde_json` crates:**
   - Violates Wilo's zero-external-dependencies architectural invariant (`Cargo.toml` stays `std`-only). SHA-256 (~100 LOC), a `std::thread::scope` work-stealing pool (~40 LOC), and a JSON emitter (~40 LOC) keep compile times instant and supply-chain surface at zero.
3. **Rec-fun (`define-fun-rec`) without fuel:**
   - Both Z3 and cvc5 support `define-fun-rec`, but unfolding depth heuristics differ across solver versions and frequently diverge on invalid conjectures. Explicit `WiloFuel` guarantees identical, deterministic bounded unfolding across `z3` and `cvc5`.

### 6.2 Compiler Module Impacts
- `src/verify/cache.rs`: Pure-Rust SHA-256 implementation, atomic two-level file cache, `std::thread::scope` parallel VC dispatcher, and `--json` serializer.
- `src/verify/smt/emit.rs`: Recursive `defspec` SCC detection and `WiloFuel` encoding parameterized by `--fuel K`.
- `src/main.rs`: Adds `--cache-dir <path>`, `--no-cache`, `--jobs <n>`, `--fuel <k>`, `--fail-fast`, and `--json` options to `wilo verify`.

---

## 7. Verification Strategy

1. **SHA-256 test vectors (`src/verify/cache.rs`):**
   - Verifies pure-Rust SHA-256 against official NIST FIPS 180-4 test vectors (`""`, `"abc"`, 448-bit / 512-bit / multi-block inputs).
2. **Cache correctness & invalidation tests (`tests/verify_cache.rs`):**
   - Run 1 populates cache (`cached: 0`); Run 2 after adding blank lines/comments hits 100% cache (`cached: N`, zero solver spawns).
   - Editing one function invalidates **only** that function's obligations (and callers whose contract changed), keeping unrelated functions cached.
   - Changing `--solver`, `--rlimit`, or `--fuel` produces distinct cache keys.
   - `--no-cache` bypasses reads and writes.
3. **Parallel determinism tests:**
   - Verifies `--jobs 1` and `--jobs 8` produce byte-for-byte identical `--json` obligation lists (ignoring `elapsed_ms`).
4. **Fuel termination tests:**
   - Proves `(ensures [r] (= (list-len (Cons 1 (Cons 2 (Nil)))) 2))` succeeds with `--fuel 2` and fails/returns `unknown` cleanly (without hanging) with `--fuel 0` or on an unprovable recursive conjecture.
