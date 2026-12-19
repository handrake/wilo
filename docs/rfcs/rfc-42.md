# RFC-42: Static Verification of Bounded Recursion Depth, Tail-Call Guarantees, and Allocation Budgets

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-13 (`docs/rfcs/rfc-13.md`), RFC-29 (`docs/rfcs/rfc-29.md`), RFC-30 (`docs/rfcs/rfc-30.md`), RFC-31 (`docs/rfcs/rfc-31.md`)
- **Target:** Static operational resource verifier (`src/verify/budget.rs`) checking `(budget :tail-recursive true :max-depth <spec-expr> :max-allocs <spec-expr>)` annotations to guarantee Wasm `return_call`/`return_call_ref` emission, bounded non-tail call stack depth, and bounded WasmGC heap allocations (`struct.new`/`array.new`)

---

## 1. Summary

Functional correctness and termination (`decreases`) alone do not guarantee that a compiled WebAssembly program will execute safely within WasmGC's runtime resource envelope:

1. **Accidental stack overflow:** WebAssembly engines enforce strict call-stack limits (typically a few thousand frames). A single refactoring mistake that moves a recursive call out of tail position silently degrades `return_call` (`O(1)` stack) into `call` (`O(n)` stack), causing runtime stack-overflow traps on large inputs.
2. **Unbounded non-tail recursion:** Tree updates (`Vec`, `OrdMap`, `HashMap`) use non-tail recursion during path copying. Proving that non-tail stack depth is bounded by a small constant (`<= 7` for 32-way `Vec`, `<= 13` for 64-bit HAMT `HashMap`, `<= 64` for AVL `OrdMap`) statically guarantees stack-overflow freedom!
3. **Hidden GC allocation regressions:** Hot-path lookups (`vec--walk-leaf`, `hashmap--get`, `ordmap--get`) and in-place builders (`bytes-builder`, RFC-10 `uniq` loops) must remain zero-allocation (or strictly bounded) to avoid WasmGC collection pauses.

RFC-42 introduces **`src/verify/budget.rs`**, a static operational resource verifier driven by optional `(budget ...)` contract clauses on `defn`s that verifies all three properties at `wilo verify` time with **zero runtime instrumentation**.

### Goals
- Statically verify `:tail-recursive true` using the exact tail-position grammar of `src/emit_wat/expr.rs`, guaranteeing `return_call` / `return_call_ref` emission and `O(1)` call stack.
- Statically verify `:max-depth <spec-expr>` via SMT VCs, proving non-tail recursion depth stays within the declared bound (preventing Wasm stack overflow traps).
- Statically verify `:max-allocs <spec-expr>` via SMT VCs aligned 1-to-1 with `src/emit_wat/`'s WasmGC `struct.new` / `array.new` instructions, proving exact allocation ceilings (including `0`-allocation hot paths).
- Emit zero extra WAT instructions or runtime counters.

### Non-Goals
- Exact wall-clock latency, CPU cycle counting, or Wasm engine-specific JIT code-size bounds.
- Tracking exact byte sizes of dynamically sized allocations (`array-concat`, `bytes-builder-push` growth); `:max-allocs` counts **WasmGC heap allocation events** (`struct.new` / `array.new`), which directly govern GC pressure and zero-allocation invariants.
- Automatic inference of polynomial allocation bounds without user-supplied `(budget ...)` clauses on recursive functions.

---

## 2. Surface Syntax: `(budget ...)` Clause

A `defn` may include an optional `(budget ...)` clause alongside `(requires ...)`, `(ensures ...)`, and `(decreases ...)`:

```clojure
(defn func-name [params...] -> RetType
  (requires ...)
  (ensures [res] ...)
  (decreases ...)
  (budget :tail-recursive true :max-depth <int-spec-expr> :max-allocs <int-spec-expr>)
  body)
```

- Any subset of `:tail-recursive`, `:max-depth`, and `:max-allocs` may be specified:
  - `:tail-recursive true` — every recursive call within the function's SCC must be in tail position.
  - `:max-depth <expr>` — non-negative `int` spec expression bounding the maximum **non-tail call frames** pushed by invoking `func-name` (not counting its own entry frame; a leaf or strictly tail-recursive function calling only leaf helpers has `:max-depth 0`).
  - `:max-allocs <expr>` — non-negative `int` spec expression bounding the maximum number of **WasmGC heap allocations** performed along any execution path of `func-name`.
- `<expr>` may reference parameters, `defspec` helpers, and `@x` models (RFC-37), e.g. `:max-allocs (+ 2 (* 2 (ordmap--height root)))` or `:max-depth (- 13 (/ shift 5))`.

---

## 3. Verification Rules (`src/verify/budget.rs`)

### 3.1 `:tail-recursive true` (Strict Tail-Call Verification)
`src/verify/budget.rs` reuses Wilo's exact tail-position definition from `src/emit_wat/expr.rs` (`AGENTS.md`):
- Tail positions: `defn`/`fn` body, last expression of `let` / `do`, both `then` and `else` branches of `if`, and every `match` arm body.
- Using the SCC decomposition from `src/typecheck/scc.rs`, for any function `f` annotated with `:tail-recursive true`:
  1. Every direct call to `f` (self-recursion) or to any peer `g` in the same SCC (mutual recursion) **must** appear in tail position.
  2. Every intra-SCC peer `g` called in tail position must also satisfy `:tail-recursive true`.
  3. Any recursive call inside a non-tail context (such as `(+ 1 (f x))`, `(let [r (f x)] ...)`, or `(Some (f x))`) fails immediately with a precise diagnostic pointing to the offending call site and the enclosing expression that prevents `return_call`.
- **Codegen cross-check:** In debug/test builds, `src/emit_wat/expr.rs` asserts that every call verified as tail-recursive indeed emits `return_call` or `return_call_ref`.

### 3.2 `:max-depth <expr>` (Bounded Non-Tail Call Stack Depth)
For a function `f(params)` with depth bound `D_f(params)` (an `int` SMT term):
1. **Non-negativity VC:** `requires(params) ==> D_f(params) >= 0`.
2. **Path depth obligation:** Traverse `f`'s body tracking path conditions (`if`/`match` guards):
   - Every **tail call** `g(args)` emits VC: `path_cond ==> D_g(args) <= D_f(params)` (tail calls reuse the current Wasm frame via `return_call` and add **0** stack frames!).
   - Every **non-tail call** `g(args)` emits VC: `path_cond ==> (+ 1 D_g(args)) <= D_f(params)`.
   - Calls to unannotated non-recursive functions automatically inline their exact leaf/DAG depth; calls to unannotated recursive functions or opaque higher-order closures without `:max-depth` fail the `:max-depth` check cleanly.

This directly proves Wilo's core collection stack-safety bounds:
- `Vec` (`std/vec.wilo`): `vec--do-set` / `vec--push-tail` (`shift <= 30`, decrementing by `5`) → **`:max-depth 7`**.
- `HashMap` (`std/hashmap.wilo`): `hashmap--insert` / `hashmap--remove` (`shift <= 60`, incrementing by `5`) → **`:max-depth 13`**.
- `OrdMap` (`std/ordmap.wilo`): `ordmap--insert` / `ordmap--remove` (AVL height invariant `h <= 64` for `len < 2^45`) → **`:max-depth 64`**.

### 3.3 `:max-allocs <expr>` (Bounded WasmGC Heap Allocations)
`budget.rs` defines an exact, syntax-directed allocation cost function `alloc_cost(expr)` matching `src/emit_wat/expr.rs` and `src/emit_wat/runtime.rs`:

| Wilo Construct | WasmGC Allocation Count | Notes |
| :--- | :---: | :--- |
| Literals/scalars (`i32`, `i64`, `f32`, `f64`, `bool`, `char`, `nil`), arithmetic, comparisons, `bit-*`, `hash` | `0` | Unboxed Wasm primitives (note: `$hash_str`/`$hash_bytes` allocate `0`) |
| `match` / `get` field access, `array-len`, `array-get`, `bytes-len`, `bytes-get*`, `str-byte-at` | `0` | Pure `struct.get` / `array.get` |
| `bytes-builder-set*` (RFC-8), `array-set!` / `array-swap!` (RFC-10) | `0` | In-place `array.set` |
| `bytes-builder-freeze b` (RFC-8 + RFC-38) | `0` if `(zero-copy-freeze? b)` else `1` | Conditional cost discharged by RFC-38 typestate! |
| `defrecord` / ADT constructor (`Some`, `HashLeaf`, `VecBranch`, ...), `tuple`, `array` literal | `1` | Single `struct.new` or `array.new_fixed` (`0` if type is elided `unit`) |
| Closure `(fn [...] ...)` | `1` | Single `struct.new $clo_N` |
| `array-set`, `array-push`, `array-insert`, `array-remove`, `array-slice`, `array-concat`, `bytes-slice`, `bytes-concat` | `1` | Single new `$arr_N` / `$bytes` (`0` for `unit` array element elision except `$arr_unit` struct) |
| `bytes-builder-new`, `bytes-builder-with-capacity`, `bytes-builder-zeroed` | `2` | `$bytes_builder` struct + backing `$bytes` array |
| `bytes-builder-push*` | `0` if `len + W <= cap` else `1` | Conditional reallocation cost discharged by RFC-38! |
| Function call `(g a1 ... ak)` | `sum(alloc(ai)) + A_g(a1 ... ak)` | Uses callee's verified `:max-allocs` bound `A_g` |

For sequencing (`let`, `do`, call arguments), `budget.rs` sums allocation costs; for branching (`if`, `match`), it checks each branch under its path condition against the function's `:max-allocs` budget `A_f(params)` (yielding a single SMT inequality `path_cond ==> branch_allocs <= A_f(params)` per exit path).

> **Accurate `Option` accounting:** Because Wilo's `(Some v)` and `(None)` are WasmGC structs (`struct.new`), direct lookup helpers like `vec--walk-leaf`, `vec--array-for`, `hashmap--get-or`, and `ordmap--get-or` satisfy **`:max-allocs 0`**, while `(Option v)` wrappers (`vec-get`, `hashmap-get`, `ordmap-get`) satisfy **`:max-allocs 1`** (allocating at most the single result `Option` wrapper, zero intermediate nodes!).

---

## 4. Compiler & Verifier Architecture Changes

| Module | Changes |
| :--- | :--- |
| `src/ast.rs` & `src/parser.rs` | Parse `(budget ...)` clauses (`:tail-recursive`, `:max-depth`, `:max-allocs`) on `defn` and attach `BudgetSpec` to AST/typed functions. |
| `src/verify/budget.rs` (new) | Implement SCC tail-call checker, non-tail depth VC generator, and WasmGC allocation-cost VC generator (integrating RFC-38's `zero-copy-freeze?` / `len + W <= cap` predicates when available). |
| `src/verify/vcgen.rs` | Invoke `budget.rs` for every function with a `(budget ...)` clause and expose verified `D_f` / `A_f` summaries to callers. |
| `src/emit_wat/expr.rs` | Debug-mode assertion verifying every `:tail-recursive true` intra-SCC call lowers to `return_call` / `return_call_ref` and allocation counts match `budget.rs` cost table. |

---

## 5. End-to-End Example

```clojure
;; Zero-allocation, O(1)-stack tail-recursive Vec leaf descent (from std/vec.wilo)
(defn ^pure vec--walk-leaf [node ^i64 i ^i64 level] -> (array a)
  (requires (and (vec--node-wf? node level)
                 (>= level 0)
                 (= (mod level 5) 0)))
  (decreases level)
  (budget :tail-recursive true :max-depth 0 :max-allocs 0)
  (if (= level 0)
    (match node
      [(VecLeaf arr) arr]
      [(VecBranch _) (unreachable)])
    (match node
      [(VecBranch children)
       (vec--walk-leaf (array-get children (bit-and (shr-u i level) 31))
                       i
                       (- level 5))]
      [(VecLeaf _) (unreachable)])))

;; Bounded-depth, bounded-allocation HAMT insert (from std/hashmap.wilo)
;; Max depth <= 13 (shift = 0, 5, ..., 60); each level allocates at most 3 objects
;; (array-set/insert + HashBitmap + result tuple).
(defn ^pure hashmap--insert [node ^i64 shift ^i64 h key val]
  -> (tuple (HashNode k v) bool)
  (requires (and (hashmap--node-wf? node shift)
                 (<= 0 shift) (<= shift 60) (= (mod shift 5) 0)))
  (decreases (- 65 shift))
  (budget :max-depth (- 13 (/ shift 5))
          :max-allocs (* 3 (- 14 (/ shift 5))))
  ...)
```

`wilo verify` proves:
1. `vec--walk-leaf` compiles to pure `return_call` (`O(1)` stack) and performs **0** WasmGC allocations.
2. `hashmap--insert` never exceeds **13** non-tail Wasm stack frames and allocates at most **42** WasmGC objects even on a full-depth 64-bit trie path.

---

## 6. Verification Strategy

1. **Tail-call verifier tests (`tests/verify_budget.rs`):**
   - Accept tail-recursive loops (self-recursive and mutually recursive SCCs) with `:tail-recursive true`.
   - Reject non-tail recursive calls wrapped in `+`, `let`, `Some`, or `array-set`, confirming exact diagnostic span.
   - Cross-check emitted `.wat` contains `return_call` (and zero non-tail `call` to SCC members) for every passing `:tail-recursive true` function.
2. **Depth & allocation budget tests (`tests/verify_budget.rs`):**
   - Verify `vec--walk-leaf` (`:max-depth 0 :max-allocs 0`), `vec-get` (`:max-depth 0 :max-allocs 1`), `hashmap--insert` (`:max-depth 13`), `ordmap--insert` (`:max-depth 64`), and `bytes-builder` zero-copy freeze (`:max-allocs 2` total for `build-empty-page` in RFC-38).
   - Negative tests: tightening `:max-depth 12` on `hashmap--insert` or adding an accidental `(tuple ...)` allocation inside a `:max-allocs 0` function fails with a concrete SMT counterexample path.
3. **Codegen consistency test:** Assert `budget.rs`'s allocation table matches actual `struct.new` / `array.new*` counts emitted by `src/emit_wat/` across a representative corpus of expressions.
