# RFC-6: Persistent Vector (`std/vec.wilo`), `Option` (`std/option.wilo`), and `unreachable`

- **Status:** Implemented
- **Date:** 2026-12-17
- **Depends on:** RFC-1 (`docs/rfcs/rfc-1.md`), RFC-2 (`docs/rfcs/rfc-2.md`), RFC-3 (`docs/rfcs/rfc-3.md`), RFC-4 (`docs/rfcs/rfc-4.md`), RFC-5 (`docs/rfcs/rfc-5.md`)
- **Target:** Pure-Wilo `std/` modules consumed via existing multi-file CLI compilation, plus one polymorphic `unreachable` built-in lowered directly to Wasm `unreachable`

---

## 1. Summary

Wilo's built-in `(array T)` (RFC-3) provides fast `O(1)` indexed reads and single-allocation construction, but `array-set` and `array-push` copy the entire array (`O(n)`), making iterative persistent construction or multi-version state updates `O(n^2)`.

Now that Wilo has recursive ADTs and records (RFC-2), immutable unboxed `(array T)` and `letrec` (RFC-3), hygienic `defmacro` (RFC-4), and integer bitwise/shift operations (RFC-5), RFC-6 introduces Wilo's first pure-Wilo standard library modules together with a single minimal compiler primitive:

1. **`unreachable` built-in (`forall a. (fn [] a)`):** Emits the stack-polymorphic Wasm `unreachable` instruction so pure-Wilo code can satisfy exhaustive `match` arms on provably unreachable internal invariants without fabricating dummy values.
2. **`std/option.wilo`:** Shared `(deftype Option [a] (None) (Some a))` and five core combinators (`option-some?`, `option-none?`, `option-unwrap-or`, `option-map`, `option-and-then`).
3. **`std/vec.wilo`:** A Clojure-style **32-way bit-partitioned persistent vector with tail optimization** (`(Vec a)`), returning `Option` on out-of-bounds indices and empty-vector operations, plus a `(vec ...)` constructor macro, conversions, and `vec-fold` / `vec-map`.

### Goals (Milestone 6)
- Keep the compiler tiny: add only `unreachable` to `src/`—no dedicated `(vec T)` IR/WAT type and no new CLI flags or module system.
- Establish the `std/` directory convention loaded via the existing multi-file CLI (`wilo run std/option.wilo std/vec.wilo app.wilo`).
- Provide persistent `(Vec a)` for **any** element type `a` (including primitives, records, ADTs, closures, nested collections, and zero-sized `unit`) without requiring `Eq`, `Ord`, or `Hash` constraints.
- Achieve `O(log₃₂ n)` indexed read/update and amortized `O(1)` `vec-push`/`vec-pop` via structural sharing and a 32-element tail buffer.
- Handle out-of-bounds and empty-vector errors explicitly with `Option` rather than trapping (`vec-get`, `vec-set`, `vec-pop`, `vec-peek`).
- Provide `vec-fold` and `vec-map` with strict left-to-right element evaluation order.
- Validate behavior and performance with integration tests (`tests/`), an example (`examples/vec.wilo`), and a micro-benchmark (`bench/micro_tests/vec_ops.wilo`).

### Non-Goals (Deferred to Future RFCs)
- A module/import system (`require`/`import`), private visibility modifiers (`defn-`), or `--std` / embedded prelude auto-loading.
- Dedicated square-bracket or reader literal syntax (e.g., `[1 2 3]`); `[...]` remains reserved for parameter, `let`, `letrec`, and `match` vectors.
- RRB-tree relaxation for `O(log₃₂ n)` `concat`/`slice`, or transients for batched mutation.
- Extended vector helpers (`vec-make`, `vec-init`, `vec-update`, `vec-filter`, `vec-concat`, `vec-slice`).
- `panic` with formatted diagnostic messages (printing to stderr before trapping).
- `Result`, `HashMap`, `HashSet`, or `OrdMap` collections (future `std/` RFCs).
- Additional array built-ins such as `array-pop` (`array-slice` on a tail of length `<= 32` is sufficient).

---

## 2. `unreachable` Built-in

### 2.1 Why It Is Needed
In a pure-Wilo 32-way trie, `VecNode` distinguishes internal `VecBranch` nodes from `VecLeaf` nodes. At runtime, the `shift` counter guarantees which variant appears at each level (`level == 0` is always a `VecLeaf`; `level >= 5` is always a `VecBranch`), but Hindley-Milner cannot prove that statically. Because `assert` returns `unit` rather than a polymorphic type `a`, impossible `match` arms cannot currently terminate cleanly without workarounds like `(array-get (array) 0)`.

### 2.2 Signature & Semantics

| Built-in | Polymorphic Scheme | Wasm Lowering | Semantics |
| :--- | :--- | :--- | :--- |
| `unreachable` | `forall a. (fn [] a)` | `unreachable` | Unconditionally traps at runtime |

- Registered in `Builtin` (`src/typecheck/builtin.rs`) as `"unreachable"`; cannot be redefined by top-level `defn`, `defmacro`, or type constructors, and may be shadowed locally in `let`/`fn`/`letrec`/`match`.
- Works both as a direct call `(unreachable)` and as a first-class function value (via the existing built-in closure wrapper machinery).
- Because Wasm's `unreachable` instruction is stack-polymorphic, it validates for every concrete return type `a`—including `unit` (zero values), primitives, and non-nullable GC references—in both tail and non-tail positions (e.g., followed by `drop` in `do` or `local.set` in `let`).
- If `a` remains unconstrained at monomorphization time (e.g., `(let [x (unreachable)] nil)`), monomorphization rejects it with the existing `"ambiguous type variable"` error.

---

## 3. Standard Library Layout & Conventions

### 3.1 Multi-File Loading
`std/option.wilo` and `std/vec.wilo` live at the repository root under `std/` and are compiled alongside user code using existing multi-file commands (no compiler/CLI changes):

```sh
wilo run std/option.wilo std/vec.wilo app.wilo
wilo build std/option.wilo std/vec.wilo app.wilo -o app.wat
wilo expand std/option.wilo std/vec.wilo app.wilo
```

Because `compile_sources_to_wat` expands macros across all companion files and lowers only definitions reachable from `main`, unused `std/` helpers incur zero emitted WAT overhead. Recommended CLI argument order is dependency-first: `std/option.wilo`, then `std/vec.wilo`, then user source files.

### 3.2 Namespace & Visibility Convention
Until Wilo introduces a module system or `defn-`, all top-level declarations share a single namespace:
- Public symbols are prefixed by their module/type in kebab-case (`option-*`, `vec-*`, `Option`, `Some`, `None`, `Vec`).
- Internal helper functions in `std/vec.wilo` use the double-hyphen prefix `vec--*` (e.g., `vec--tail-offset`, `vec--array-for`, `vec--push-tail`, `vec--new-path`, `vec--do-set`, `vec--pop-tail`, `vec--fold-node`, `vec--map-node`).
- `VecNode`, `VecBranch`, and `VecLeaf` are internal representation types; callers must not construct or pattern-match on them directly.
- Existing tests or programs that declare their own `(deftype Option [a] (None) (Some a))` remain unaffected unless they also pass `std/option.wilo` on the CLI.

---

## 4. `std/option.wilo` Surface

```clojure
(deftype Option [a]
  (None)
  (Some a))
```

| Function | Polymorphic Type | Semantics |
| :--- | :--- | :--- |
| `option-some?` | `forall a. (fn [(Option a)] bool)` | Returns `true` for `(Some _)`, `false` for `(None)` |
| `option-none?` | `forall a. (fn [(Option a)] bool)` | Returns `true` for `(None)`, `false` for `(Some _)` |
| `option-unwrap-or` | `forall a. (fn [(Option a) a] a)` | Returns `x` for `(Some x)`, otherwise the eagerly evaluated `default` |
| `option-map` | `forall a b. (fn [(fn [a] b) (Option a)] (Option b))` | Returns `(Some (f x))` for `(Some x)`, otherwise `(None)` |
| `option-and-then` | `forall a b. (fn [(fn [a] (Option b)) (Option a)] (Option b))` | Returns `(f x)` for `(Some x)`, otherwise `(None)` |

*Argument-order convention:* Inspection/unwrapping functions take the `Option` first (matching `->`), while higher-order combinators (`option-map`, `option-and-then`) take `f` first and the container last (matching `->>` and `examples/list.wilo`).

---

## 5. `std/vec.wilo` Design & Surface

### 5.1 Representation & Invariants

Branching factor is `B = 32` (`BITS = 5`, `MASK = 31`). All lengths and indices use `i64`, matching RFC-3 `array` and `str`.

```clojure
(deftype VecNode [a]
  (VecBranch (array (VecNode a)))
  (VecLeaf (array a)))

(defrecord Vec [a]
  [^i64 len
   ^i64 shift
   ^(VecNode a) root
   ^(array a) tail])
```

Unlike Java/Clojure's fixed-size 32-element nullable `Object[]`, Wilo's `VecNode` stores variable-length non-nullable `(array ...)` slices (`1..=32` elements; `0` only for the empty `root`).

Let `tail-offset(len)` be:

```text
tail-offset(len) = 0                               if len < 32
tail-offset(len) = (bit-and (- len 1) (bit-not 31)) otherwise
```

*(Equivalently, `tail-offset(len)` is the largest multiple of `32` strictly less than `len` for `len > 0`, e.g., `0` for `len = 32`, `32` for `len = 33..=64`, `64` for `len = 65`.)*

Every `Vec` maintains the following invariants:
1. **Length:** `len >= 0`.
2. **Empty vector (`len == 0`):** `shift == 5`, `root == (VecBranch (array))`, `tail == (array)`.
3. **Non-empty tail (`len > 0`):** `1 <= (array-len tail) <= 32` and `(array-len tail) == (- len (tail-offset len))`. Indices `tail-offset(len)..len` reside in `tail` at offset `i - tail-offset(len)`.
4. **Packed trie (`len > 32`):** Indices `0..tail-offset(len)` reside in `root`. Every `VecLeaf` stored in the trie has length **exactly 32** (so `tail-offset(len)` is always divisible by 32), and every `VecBranch` along the trie has length in `1..=32` (with all branches except possibly the rightmost at each level having length 32). When `len <= 32`, `root` is `(VecBranch (array))` and is never indexed.
5. **Shift:** `shift >= 5` and `shift % 5 == 0`. `root` is always a `VecBranch` at bit-level `shift`. Children of a `VecBranch` at `level > 5` are `VecBranch` nodes at `level - 5`; children at `level == 5` are `VecLeaf` nodes at `level == 0`. Thus the trie alone (excluding `tail`) holds up to `32 * 2^shift = 2^(shift + 5)` elements.
   - Note: For any `len <= i64::MAX` (`2^63 - 1`), `(shr-u len 5) < 2^58 < 2^60`, so `shift` never exceeds `60` and `(shl 1 shift)` never wraps modulo 64.
6. **Canonical minimal height:** Whenever `shift > 5`, `root` has at least 2 children (so the trie shrinks immediately on `vec-pop` when the second top-level subtree empties).

### 5.2 Core Algorithms

- **Lookup (`vec--array-for v i`, precondition `0 <= i < len`):**
  - If `i >= (tail-offset len)`, return `tail`.
  - Otherwise walk down from `root` starting at `level = shift` while `level > 0`, selecting child `(bit-and (shr-u i level) 31)` and decrementing `level` by `5`. At `level == 0`, extract the `VecLeaf` array (calling `(unreachable)` on any mismatched variant).
  - `vec-get v i` checks `0 <= i < len`, returning `(Some (array-get (vec--array-for v i) (bit-and i 31)))` or `(None)`.
- **Update (`vec-set v i val`):**
  - If `i < 0` or `i >= len`, return `(None)`.
  - If `i >= (tail-offset len)`, return `(Some (Vec len shift root (array-set tail (bit-and i 31) val)))`.
  - Otherwise recursively path-copy from `root` at `level = shift` down to `level == 0`, replacing only the single child/element along the path (`array-set`). Return `(Some (Vec len shift new-root tail))`.
- **Append (`vec-push v val`):**
  - If `(< (- len (tail-offset len)) 32)` (i.e., `tail` has fewer than 32 elements), return `(Vec (+ len 1) shift root (array-push tail val))`.
  - Otherwise `tail` is full (`len` is a positive multiple of 32). Wrap `tail` as `tail-node = (VecLeaf tail)` and build `new-tail = (array val)`:
    - **Root overflow:** If `(> (shr-u len 5) (shl 1 shift))` (e.g., `len == 1056` at `shift == 5`, where `33 > 32`), allocate `new-root = (VecBranch (array root (vec--new-path shift tail-node)))` and `new-shift = (+ shift 5)`, where `vec--new-path` wraps `tail-node` in `level / 5` single-child `VecBranch` nodes.
    - **Fits in current root:** Insert `tail-node` at `subidx = (bit-and (shr-u (- len 1) level) 31)` via `vec--push-tail shift root tail-node len`, using `array-push` when appending a new rightmost child (`subidx == (array-len children)`) and `array-set` when descending into an existing rightmost child. Keep `new-shift = shift`.
- **Pop (`vec-pop v`):**
  - If `len == 0`, return `(None)`.
  - If `len == 1`, return `(Some (vec-empty))`.
  - If `(> (- len (tail-offset len)) 1)`, return `(Some (Vec (- len 1) shift root (array-slice tail 0 (- (array-len tail) 1))))`.
  - Otherwise `tail` has length 1 and `len >= 33`:
    - `new-tail = (vec--array-for v (- len 2))` (the last leaf currently in the trie).
    - `vec--pop-tail shift root len` returns `(Option (VecNode a))`, pruning the rightmost leaf (using `subidx = (bit-and (shr-u (- len 2) level) 31)`) and collapsing empty branches upward via `(None)` or `array-slice children 0 subidx`.
    - If `vec--pop-tail` returns `(None)` (transition `len = 33 -> 32`), set `new-root = (VecBranch (array))`, `new-shift = 5`.
    - Else if `shift > 5` and the returned `VecBranch` has length 1, collapse one level: `new-root = (array-get children 0)`, `new-shift = (- shift 5)`.
    - Return `(Some (Vec (- len 1) new-shift new-root new-tail))`.
- **Fold & Map (`vec-fold`, `vec-map`):**
  - `vec-fold` traverses `root` recursively in index order `0..tail-offset(len)` (avoiding repeated root-to-leaf lookups), then folds `tail` left-to-right.
  - `vec-map` recursively transforms each `VecLeaf` and `tail` with `array-init` in left-to-right order, preserving the exact `len`, `shift`, and trie shape without rebuilding through `vec-push`.
- **Conversions (`vec-from-array`, `vec-to-array`):**
  - `vec-from-array` folds `vec-push` over `0..(array-len arr)` (or constructs 32-element chunks directly), yielding `O(n)` time.
  - `vec-to-array` uses `array-init` of length `len` (single output allocation, `O(n log₃₂ n)`). Note that if `len > i32::MAX`, `array-init` traps per RFC-3.

### 5.3 Public API

#### Constructor Macro
```clojure
(defmacro vec [elems ...]
  (vec-from-array (array elems ...)))
```
*(Like `(array)` and `(vec-empty)`, an unconstrained empty `(vec)` requires contextual typing or `(as (Vec i64) (vec))` at monomorphization time.)*

#### Functions

| Function | Polymorphic Type | Time Complexity | Semantics |
| :--- | :--- | :--- | :--- |
| `vec-empty` | `forall a. (fn [] (Vec a))` | `O(1)` | Returns an empty `Vec` |
| `vec-len` | `forall a. (fn [(Vec a)] i64)` | `O(1)` | Returns number of elements |
| `vec-empty?` | `forall a. (fn [(Vec a)] bool)` | `O(1)` | Returns `true` iff `len == 0` |
| `vec-get` | `forall a. (fn [(Vec a) i64] (Option a))` | `O(log₃₂ n)` | `(Some elem)` at index `i`, or `(None)` if out of bounds |
| `vec-set` | `forall a. (fn [(Vec a) i64 a] (Option (Vec a)))` | `O(log₃₂ n)` | `(Some new-vec)` with index `i` replaced, or `(None)` if out of bounds |
| `vec-push` | `forall a. (fn [(Vec a) a] (Vec a))` | Amortized `O(1)` | Returns new `Vec` with `val` appended at the end |
| `vec-pop` | `forall a. (fn [(Vec a)] (Option (Vec a)))` | Amortized `O(1)` | `(Some new-vec)` without last element, or `(None)` if empty |
| `vec-peek` | `forall a. (fn [(Vec a)] (Option a))` | `O(1)` | `(Some last-elem)` from `tail`, or `(None)` if empty |
| `vec-from-array` | `forall a. (fn [(array a)] (Vec a))` | `O(n)` | Builds a `Vec` containing the elements of `arr` |
| `vec-to-array` | `forall a. (fn [(Vec a)] (array a))` | `O(n log₃₂ n)` | Materializes a contiguous `(array a)` in a single allocation |
| `vec-fold` | `forall a b. (fn [(fn [b a] b) b (Vec a)] b)` | `O(n)` | Left-to-right fold `f(acc, elem)` starting from `init` |
| `vec-map` | `forall a b. (fn [(fn [a] b) (Vec a)] (Vec b))` | `O(n)` | Applies `f` left-to-right, returning a `Vec` of the same length |

*Argument-order convention:* `vec-get`, `vec-set`, `vec-push`, `vec-pop`, `vec-peek` take the `Vec` first (matching `array-*` and `->`); `vec-fold` and `vec-map` take `f` first and the `Vec` last (matching Clojure `reduce`/`map` and `->>`).

---

## 6. Compiler & Tooling Changes

1. **`src/typecheck/builtin.rs`:** Add `Builtin::Unreachable`, mapped from `"unreachable"`, with scheme `forall a. (fn [] a)`.
2. **`src/emit_wat/expr.rs`:** Handle `Builtin::Unreachable` in `emit_builtin` by emitting `unreachable`. (Because `src/lower/monomorphize.rs` already lowers non-array built-ins generically via `LoweredExprKind::BuiltinOp`, no lowering changes are expected beyond verifying first-class wrappers and `unit` returns.)
3. **`std/option.wilo` & `std/vec.wilo`:** Add the two pure-Wilo standard library files implementing Sections 4 and 5.
4. **`bench/bench.py`:** Parse optional leading `;; depends: <path>...` comment directives (resolved relative to the repository root) in benchmark files and pass those files between `bench_support.wilo` and the benchmark file when invoking `wilo build`. Unrelated benchmarks without the directive are unaffected.
5. **`examples/vec.wilo` & `README.md`:** Add a runnable example demonstrating `Option` and `Vec`, and document `std/` in `README.md` upon implementation.

---

## 7. End-to-End Example

```clojure
;; Run with: wilo run std/option.wilo std/vec.wilo examples/vec.wilo

(defn main []
  (let [v0 (vec 10 20 30)
        v1 (vec-push v0 40)
        v2 (option-unwrap-or (vec-set v1 1 99) (vec-empty))
        v3 (option-unwrap-or (vec-pop v2) (vec-empty))
        sum (vec-fold (fn [acc x] (+ acc x)) 0 (vec-map (fn [x] (* x 2)) v3))]
    ;; Original versions remain unchanged (structural sharing)
    (assert (= (option-unwrap-or (vec-get v0 1) -1) 20))
    (assert (= (vec-len v0) 3))
    (assert (= (option-unwrap-or (vec-get v2 1) -1) 99))
    (assert (= (option-unwrap-or (vec-peek v3) -1) 30))
    ;; Out-of-bounds and empty operations return None
    (assert (option-none? (vec-get v0 -1)))
    (assert (option-none? (vec-get v0 3)))
    (assert (option-none? (vec-pop (as (Vec i64) (vec-empty)))))
    ;; (10 + 99 + 30) * 2 = 278
    (assert (= sum 278))
    (println "RFC6_OK")))
```

---

## 8. Verification Strategy

1. **`unreachable` built-in tests (`tests/core.rs`, `tests/diagnostics.rs`):**
   - Traps with `unreachable` in `wasmtime` when executed; validates cleanly when unreached inside `match` arms returning primitives (`i64`), GC references (`str`, `(array i64)`), closures, and `unit`.
   - Works in both tail and non-tail positions and as a first-class function value.
   - Rejects top-level redefinition of `unreachable` and rejects unconstrained `(unreachable)` with `"ambiguous type variable"`.
2. **`Option` & `Vec` integration tests (`tests/collections.rs`, compiled with `compile_sources_to_wat`):**
   - `Option` helpers (`option-some?`, `option-none?`, `option-unwrap-or`, `option-map`, `option-and-then`).
   - Empty vector `(vec-empty)` and `(vec)`, single-element push/pop (`0 -> 1 -> 0`), negative and `>= len` indices returning `(None)`.
   - Exact trie height and tail boundaries: `len = 31, 32, 33, 63, 64, 65, 1024, 1055, 1056, 1057, 1088, 1089` (covering `tail` fill/drain, first trie insert, `shift = 5 -> 10` growth at `1056 -> 1057`, and `shift = 10 -> 5` shrink at `1057 -> 1056`).
   - Structural sharing / persistence: updating and popping derived vectors leaves earlier snapshots intact across all boundaries.
   - Polymorphism: `(Vec i64)`, `(Vec f32)`, `(Vec str)`, `(Vec (tuple i64 bool))`, nested `(Vec (Vec i64))`, and `(Vec unit)` (including left-to-right side-effect ordering in `vec-fold` and `vec-map`).
   - `vec-from-array` / `vec-to-array` round-trips across sizes `0`, `1`, `32`, `33`, `1057`, plus `vec-fold` and `vec-map` correctness.
   - `expand_sources_to_source` round-trip compatibility for `std/option.wilo` + `std/vec.wilo` + a caller using `(vec ...)`.
3. **Example & benchmark:**
   - `examples/vec.wilo` compiles and prints `RFC6_OK` via `wilo run`.
   - `bench/micro_tests/vec_ops.wilo` (using `;; depends: std/option.wilo std/vec.wilo`) benchmarks `vec-push`, `vec-get`, `vec-set`, and `vec-pop` and passes `python3 bench/bench.py --smoke`.
4. **Standard compiler checks:**
   - `cargo fmt --all -- --check`, `RUSTFLAGS="-D warnings" cargo check --all-targets`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` with zero warnings.
