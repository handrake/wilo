# RFC-10: Minimal Uniqueness Types for Pure In-Place Updates (Exploratory)

- **Status:** Implemented
- **Date:** 2026-12-18
- **Depends on:** RFC-2 (`docs/rfcs/rfc-2.md`), RFC-3 (`docs/rfcs/rfc-3.md`), RFC-8 (`docs/rfcs/rfc-8.md`)
- **Target:** Optional, benchmark-gated post-HM uniqueness checker (`src/typecheck/uniqueness.rs`) enabling zero-copy in-place updates on `(array T)` and `bytes` without lifetimes, a Rust-style borrow checker, or breaking Wilo's pure-immutability guarantees

---

## 1. Summary

Wilo targets **WasmGC**, a tracing garbage collector with no runtime reference counts. Unlike reference-counted languages (Koka, Lean 4, Swift), Wilo cannot dynamically inspect `refcount == 1` to reuse heap allocations in place. RFC-8 addresses binary construction with a monomorphic `bytes-builder` backed by a runtime `frozen` flag, which covers 4 KiB page framing, serialization, and Bloom filters with minimal compiler complexity.

If profiling of larger pure-Wilo workloads (e.g., `Vec` bulk construction, persistent B-tree node splitting, sorting, or compaction) demonstrates that copying polymorphic `(array T)` values remains a significant bottleneck even after RFC-8, RFC-10 proposes a **minimal, Futhark/Clean-inspired uniqueness type system** that permits statically verified in-place updates while keeping Wilo semantically pure.

> **Deferred / Benchmark-Gated:** This RFC is an exploratory design draft. Implementation should only begin after RFC-7..RFC-9 are landed and real benchmarks confirm that polymorphic in-place updates justify the added type-checker complexity (see Section 6 for adoption criteria and alternatives).

### Goals (Milestone 10, if adopted)
- Enable safe, zero-overhead in-place mutation of unique `(array T)` and `bytes` values while preserving referential transparency (no observable aliasing).
- **No lifetimes (`'a`) and no Rust-style borrow checker:** WasmGC handles deallocation (no dangling pointers), and non-escaping borrows cannot be stored or returned.
- **Zero impact on existing code:** All unannotated types remain `shared` (immutable) with identical syntax and semantics.
- Keep the checker modular and small: implement it as a dedicated post-HM pass (`src/typecheck/uniqueness.rs`) over `TypedProgram` rather than entangling it with HM unification.

### Non-Goals (Deferred / Out of Scope)
- Storable or returnable borrowed references (no `Holder<&'a T>`, no lifetime annotations, no NLL, no `Pin`, no variance).
- Uniqueness polymorphism in Phase 1 (functions cannot be polymorphic over `uniq` vs `shared` qualifiers).
- Capturing `uniq` values inside closures in Phase 1 (no `FnOnce` / `FnMut` distinction).
- User-defined unique `defrecord` / `deftype` containers or manual `drop` / linear resource obligations in Phase 1 (values are *affine*, not strictly linear: dropping an unused `uniq` value is allowed and collected by WasmGC).

---

## 2. Core Model & Syntax

### 2.1 Two Qualifiers: `shared` and `uniq`
Every heap-allocated array/byte type carries a uniqueness qualifier:
- `shared` (default, unannotated): may be aliased and read freely; never mutated.
- `uniq` (annotated as `(uniq T)`, e.g., `(uniq (array i64))`): guaranteed to have **at most one live reference** at the point of use. Using the S-expression form `(uniq T)` rather than a `*T` prefix avoids any lexer/parser ambiguity with the `*` multiplication operator.

### 2.2 Three Simple Rules
1. **Affine consumption (use at most once):** A binding of type `(uniq T)` may be *consumed* (passed to a `(uniq T)` parameter, returned, or coerced to `shared`) at most once along any control-flow path.
   - Using it once in the `then` branch and once in the `else` branch of `if` (or once per `match` arm) is valid.
   - Using it twice sequentially or twice as arguments in the same call is a compile-time error.
   - Not using it at all is valid (WasmGC reclaims it).
2. **One-way coercion (`uniq` → `shared`):** A `(uniq T)` may be silently passed where a `shared` `T` is expected (equivalent to zero-cost `freeze`). Once coerced, the binding is consumed and cannot become `uniq` again without an explicit copy (`array-clone-uniq` / `bytes-clone-uniq`).
3. **Non-escaping read-only borrows (`(read T)`):** A function parameter annotated with `(read T)` may be read without consuming a caller's `(uniq T)` (or called with a `shared` `T`). Inside the callee, a `(read T)` binding:
   - **May** be passed to other `(read T)` parameters (including built-ins like `array-len` and `array-get`).
   - **Must NOT** be returned, stored into any `tuple`, `record`, ADT variant, or `array`, or captured by any `fn` / `letrec` closure.
   - Because borrows can never outlive the single call frame, **no lifetime parameters are needed**.

### 2.3 Illustrative Example
```clojure
(defn fill-squares [^i64 i ^i64 n ^(uniq (array i64)) xs] -> (uniq (array i64))
  (if (= i n)
    xs
    (fill-squares (+ i 1) n (array-set! xs i (* i i)))))

(defn sum-first-last [^(read (array i64)) xs] -> i64
  (let [n (array-len xs)]
    (+ (array-get xs 0) (array-get xs (- n 1)))))

(defn main []
  (let [u0 (array-make-uniq 10 0)
        u1 (fill-squares 0 10 u0)       ;; u0 consumed; updated in place
        total (sum-first-last u1)       ;; u1 borrowed for one call only, still unique
        u2 (array-set! u1 0 total)      ;; u1 consumed in place
        frozen (as (array i64) u2)]     ;; zero-cost uniq -> shared freeze
    (assert (= (array-get frozen 0) 81))
    (println "RFC10_OK")))
```

Invalid examples rejected at compile time:
```clojure
;; Error: `u` consumed more than once
(let [u (array-make-uniq 4 0)
      a (array-set! u 0 1)
      b (array-set! u 1 2)]
  a)

;; Error: `(read ...)` parameter cannot escape via return or closure
(defn bad-escape [^(read (array i64)) xs] -> (array i64) xs)
(defn bad-capture [^(read (array i64)) xs] -> (fn [] i64) (fn [] (array-len xs)))

;; Error: `(uniq ...)` cannot be captured by a closure (Phase 1)
(let [u (array-make-uniq 4 0)
      f (fn [] (array-set! u 0 1))]
  f)
```

---

## 3. Initial Built-in Surface (Phase 1)

| Built-in | Type | WasmGC Lowering |
| :--- | :--- | :--- |
| `array-make-uniq` | `forall a. (fn [i64 a] (uniq (array a)))` | Reuses existing `$arr_N_make` |
| `array-clone-uniq` | `forall a. (fn [(read (array a))] (uniq (array a)))` | Allocates `$arr_N` + `array.copy` |
| `array-set!` | `forall a. (fn [(uniq (array a)) i64 a] (uniq (array a)))` | Bounds check + `array.set` in place, returns same ref |
| `array-swap!` | `forall a. (fn [(uniq (array a)) i64 i64] (uniq (array a)))` | Bounds check + 2× `array.set` in place, returns same ref |
| `array-len` | `forall a. (fn [(read (array a))] i64)` | Existing `array.len` |
| `array-get` | `forall a. (fn [(read (array a)) i64] a)` | Existing `$arr_N_get` |

*Note on codegen:* Because Wilo's `$arr_N` is already emitted as `(type $arr_N (array (mut T)))`, **no new WasmGC heap types or boxing are required**—`(uniq (array T))` lowers to the exact same `(ref $arr_N)` as `(array T)`.

*Note on `letrec` / loops:* Tail-recursive loops pass `(uniq T)` in and return `(uniq T)` out (pass-and-return), compiling to direct `return_call` with zero allocations.

---

## 4. Idiomatic Patterns Without Storable Borrows

Without storable `&'a T` references, programs follow patterns already idiomatic in Wilo and storage engines:
1. **Indices / handles:** Store `PageId`, `NodeId`, or `(Span offset len)` instead of interior pointers.
2. **Build unique, freeze shared:** Perform bulk mutation on `(uniq T)`, then coerce to `shared` for caching, snapshots, and closures.
3. **Move ownership:** Return or pass `(uniq T)` directly into the owner that consumes it.
4. **Internal iterators:** Pass closures to `fold` / `for-each` instead of returning `Iter<'a, T>` objects.
5. **Copy scalars:** Primitive `i64`/`f64`/`bool` values are freely copied.

---

## 5. Compiler Changes (If Adopted)

1. **`src/ast.rs` & `src/parser.rs`:** Parse optional `(uniq T)` (and `(read T)` on parameters).
2. **`src/types.rs` & `src/typecheck/infer.rs`:** Preserve qualifier annotations through HM inference (erasing qualifiers during unification, keeping Phase 1 HM rules intact, and adding the standard syntactic value restriction for polymorphic `let` bindings producing `(uniq ...)` if `let`-generalization is ever enabled on them).
3. **`src/typecheck/uniqueness.rs` (new):** Dedicated single-pass analysis over `TypedProgram` tracking `Live` / `Consumed` / `Borrowed` sets per local binding, joining `if`/`match` branches conservatively (consumed in either branch → consumed after), rejecting double-consumption, rejecting `(read T)` escapes, and rejecting `(uniq T)` closure captures.
4. **`src/typecheck/builtin.rs` & `src/emit_wat/runtime.rs`:** Add `array-make-uniq`, `array-clone-uniq`, `array-set!`, `array-swap!`.

---

## 6. Alternatives & Adoption Criteria

### Primary Alternative: Runtime-Frozen `transient` Collections (Clojure Style)
Instead of adding a uniqueness checker, Wilo could extend RFC-8's runtime `frozen` flag pattern to a polymorphic `(mut-array a)` (plus the HM value restriction) and implement `transient` / `persistent!` wrappers for `Vec` and `OrdMap` in `std/`.
- **Pros:** Smaller compiler change, supports storing transients in records/closures without static escape rules.
- **Cons:** Runtime freeze checks on every write; accidental post-freeze use traps at runtime instead of failing at compile time.

### Adoption Criteria
Move RFC-10 from `Draft` to implementation **only if**:
1. Benchmarks after RFC-7..RFC-9 (e.g., in-place sorting, `Vec` bulk build, B-tree node splits, LSM compaction) show `> 2×` overhead specifically attributable to polymorphic `(array T)` copying rather than GC allocation or I/O.
2. Static compile-time guarantees (catching use-after-freeze/aliasing at compile time) are preferred over Clojure-style runtime-frozen `transient` wrappers.
3. The `src/typecheck/uniqueness.rs` pass remains self-contained and clean (target: `< 600` LOC for Phase 1).
