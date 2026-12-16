# RFC-1: Wilo Core Language & WasmGC Compiler Architecture (Milestone 1)

- **Status:** Implemented
- **Date:** 2026-12-16
- **Target:** WebAssembly Text Format (`.wat`) with WasmGC + `tail-call`, executed via `wasmtime`

---

## 1. Summary

Wilo is a statically typed, purely immutable, multi-argument functional programming language with Clojure-style S-expression syntax, compiled directly from a zero-dependency Rust compiler into standalone WebAssembly Text Format (`.wat`) targeting **WasmGC** and the **`tail-call`** proposal.

Milestone 1 establishes the vertical slice from source code to runnable Wasmtime execution: constrained Hindley-Milner type inference, full monomorphization (no boxing), unboxed closure subtyping, proper tail calls, and minimal WASI stdout I/O.

### Goals (Milestone 1)
- Purely immutable functional core with Clojure-style S-expression syntax.
- Rank-1 Hindley-Milner type inference with built-in numeric/comparison constraints.
- Zero boxing: full monomorphization directly onto Wasm primitive and WasmGC reference types.
- First-class closures lowered to WasmGC struct subtyping (`rec`, `sub`, `sub final`, `ref.cast`, `call_ref`).
- Proper tail calls via Wasm's `return_call` and `return_call_ref`.
- Direct `.wat` emission from a zero-dependency (`std`-only) Rust compiler.
- Standalone `.wat` output runnable directly with the `wasmtime` CLI via a minimal WASI Preview 1 shim.

### Non-Goals (Deferred to Future RFCs)
- Macros and runtime `eval` / REPL.
- Compound user data types: tuples, records, ADTs, and pattern matching (`match` via `br_on_cast`).
- Strings, arrays, and collection standard library.
- Mutable state (`set!`, mutable refs) and local recursive bindings (`letrec`).
- User-defined typeclasses / traits.
- Direct `.wasm` binary emission.

---

## 2. Language Surface (Milestone 1)

### 2.1 Lexical Conventions & Literals
- Line comments begin with `;`.
- Commas (`,`) are treated as whitespace (Clojure-style).
- Identifiers allow kebab-case and standard Lisp symbols (e.g. `print-char`, `apply-twice`, `<=`).
- Reserved special forms in call-head position: `defn`, `fn`, `let`, `if`, `do`, `as`, `and`, `or`. Reserved literal keywords: `true`, `false`, `nil`. Top-level `defn` cannot redefine built-in names (local `let`/`fn` bindings may shadow them).
- Literals:
  - **Integers:** `42` (polymorphic `Int`, defaults to `i64`), `42i32`, `42i64` (validated to fit the target `i32`/`i64` signed range once concretized)
  - **Floats:** `3.14` (polymorphic `Float`, defaults to `f64`), `3.14f32`, `3.14f64`
  - **Booleans:** `true`, `false`
  - **Unit:** `nil`
  - **Characters:** single characters (`\a`, `\0` for digit `'0'`) and named escapes (`\space`, `\newline`, `\tab`, `\return`, `\nul`), stored as Unicode scalar values in `i32`

### 2.2 Core Forms
```clojure
;; Top-level function definition (mutually recursive across top-level defs; implicit `do` body)
(defn name [x y]
  body...)

;; Optional type annotations on parameters / return type (function type syntax: `(fn [T1 T2] R)`)
(defn add [^i32 x ^i32 y] -> i32
  (+ x y))

;; Anonymous closure (optional parameter/return annotations; implicit `do` body)
(fn [^i32 x y] -> i32
  body...)

;; Sequential, non-recursive local bindings (optional `^T` annotations; implicit `do` body)
(let [^i64 a 1
      b (+ a 2)]
  (* a b))

;; Conditional expression (else branch is mandatory; both branches must unify to the same type)
(if cond
  then-expr
  else-expr)

;; Sequencing (evaluates expressions left-to-right; returns the last value; empty `(do)` evaluates to `nil`)
(do e1 e2 e3)

;; Explicit type ascription (unifies with type `T`; does not perform numeric casts/coercions)
(as i32 42)

;; Function application (multi-argument, not auto-curried)
(f arg1 arg2)
```

### 2.3 Built-in Operations & I/O
- **Arithmetic:** binary `+`, `-`, `*`, `/` (`Num`), unary negation `(- x)` (`Num`), binary `%` (`Int`). Integer `/` and `%` are signed (`div_s`, `rem_s`, trapping on division by zero or `MIN / -1` per Wasm semantics). Numeric/character conversion primitives are deferred past Milestone 1.
- **Comparison:** binary `=`, `!=` (`Eq`), binary `<`, `<=`, `>`, `>=` (`Ord`). Integer ordering is signed (`lt_s`, etc.), `char` ordering is unsigned (`lt_u`, etc.), and float equality/ordering follows standard Wasm IEEE 754 instructions (`f32.eq`, `f64.lt`, etc.).
- **Boolean:** `not` of type `(fn [bool] bool)`, plus variadic (0..N) short-circuiting special forms `and` / `or` (desugared to nested `if`, with `(and)` = `true` and `(or)` = `false`; not first-class values).
- **I/O:** `(print-char c)` of type `(fn [char] unit)`.
- **Entrypoint:** Every executable module defines `(defn main [] ...)` with type `(fn [] unit)`.

---

## 3. Type System

### 3.1 Types
- **Primitives:** `i32`, `i64`, `f32`, `f64`, `bool`, `char`, `unit`
- **Functions:** `(fn [T1 T2 ... Tn] R)` (arity is part of the type; functions are not curried)

### 3.2 Constrained Rank-1 Hindley-Milner Inference
Type variables carry an optional built-in constraint:

| Constraint | Satisfied By | Default (when unconstrained) |
| :--- | :--- | :--- |
| `None` | Any type | *(compile error if still unresolved at monomorphization)* |
| `Num` | `i32`, `i64`, `f32`, `f64` | `i64` |
| `Int` | `i32`, `i64` | `i64` |
| `Float` | `f32`, `f64` | `f64` |
| `Eq` | `i32`, `i64`, `f32`, `f64`, `bool`, `char`, `unit` | *(compile error if still unresolved)* |
| `Ord` | `i32`, `i64`, `f32`, `f64`, `char` | *(compile error if still unresolved)* |

- **Unification:** Unifying two constrained type variables intersects their constraint sets (e.g. `Num ∩ Int = Int`, `Eq ∩ Num = Num`, `Ord ∩ Float = Float`; `Int ∩ Float` is a type error). Unifying a constrained type variable with a concrete type checks membership.
- **Generalization:** Only top-level `defn` bindings generalize free type variables while preserving their constraints (e.g. `(defn add [x y] (+ x y))` infers `forall 'a: Num. (fn ['a 'a] 'a)`). Local `let` bindings are monomorphic in Milestone 1 (no `let`-polymorphism).
- **Mutual Recursion & Polymorphism:** Top-level definitions are grouped into strongly connected components (SCCs) in dependency order. Within an SCC, recursive references share monomorphic inference variables (standard HM—polymorphic recursion is rejected). After solving an SCC, its bindings are generalized for downstream callers. Because polymorphism is Rank-1 and polymorphic recursion is disallowed, monomorphization is guaranteed to terminate.
- **Defaulting:** During monomorphization from `main`, any remaining unconstrained numeric type variables default (`Int`/`Num` -> `i64`, `Float` -> `f64`). Because `Eq`/`Ord` intersected with `Num`/`Int`/`Float` already narrow to those numeric constraints during unification, standalone unresolved `Eq`, `Ord`, or `None` variables are compile errors.

---

## 4. Compilation Pipeline

The compiler is implemented in `std`-only Rust with no external crate dependencies and no heavy SSA/CFG intermediate representation:

```
Source (.wilo)
  -> Lexer & S-Expression Parser
  -> AST
  -> Constrained HM Type Inference (Typed AST)
  -> Monomorphization & Closure Lifting (Concrete Module)
  -> Direct Stack-Machine WAT Emitter (.wat)
```

1. **Parse:** Tokenize S-expressions with source spans and parse into surface AST forms (`defn`, `fn`, `let`, `if`, `do`, `as`, calls, literals).
2. **Typecheck:** Resolve names, compute top-level SCCs, run constrained HM inference, validate `main : (fn [] unit)`, and attach resolved types/schemes to AST nodes.
3. **Monomorphize & Closure Lift:**
   - Starting from `main`, walk reachable expressions and specialize every polymorphic `defn` call for each concrete argument/return type tuple.
   - Perform flat closure conversion: compute free variables (including variables transitively required by nested lambdas) for every `fn` expression, lift each lambda body to a top-level concrete Wasm function, and record its closure subtype layout.
   - When a top-level `defn` or built-in operator (`+`, `not`, `print-char`, etc.) is used as a first-class value (not directly called), synthesize a monomorphized zero-capture closure wrapper for it.
4. **Emit WAT:** Emit WasmGC `rec` type definitions (in topological dependency order) and closure subtypes, WASI imports and exported 1-page scratch memory, `(elem declare func ...)`, the `print-char` shim, lifted/monomorphized functions (with unique mangled/indexed WAT identifiers and distinct Wasm locals for shadowed `let` bindings), and the `_start` wrapper.

---

## 5. WasmGC & Tail-Call Lowering

### 5.1 Primitive Mapping & Zero-Sized `unit`
| Wilo Type | Wasm Type |
| :--- | :--- |
| `i32` | `i32` |
| `i64` | `i64` |
| `f32` | `f32` |
| `f64` | `f64` |
| `bool` | `i32` (`0` = `false`, `1` = `true`) |
| `char` | `i32` |
| `unit` | **Elided (0-width)** |

**Elided `unit` rules:**
- `unit` parameters are omitted from Wasm function signatures and call arguments.
- Functions returning `unit` have no `(result ...)` clause.
- `unit` captured variables are omitted from closure struct fields.
- `let` bindings of type `unit` do not allocate a Wasm local; their initializer is evaluated solely for side effects.
- Evaluating a `unit`-typed expression executes its side effects and leaves 0 values on the Wasm operand stack. In `do` (and implicit `do` bodies), non-final expressions emit `drop` if non-`unit` and emit no `drop` if `unit`.
- `Eq` on `unit` (`=`, `!=`) evaluates both operands left-to-right for side effects and produces `i32.const 1` (for `=`) or `i32.const 0` (for `!=`).
- `nil` emits no instructions.

### 5.2 Closures (Unboxed WasmGC Subtyping)
Each distinct post-unit-elision concrete closure signature emits a mutually recursive `rec` group pairing a base closure struct with its typed function signature. For higher-order closure signatures that reference other closure types, `rec` groups are emitted in topological dependency order (inner closure types before outer ones):

```wat
(rec
  (type $clo_i64_to_i64 (sub (struct (field $code (ref $fn_i64_to_i64)))))
  (type $fn_i64_to_i64 (func (param (ref $clo_i64_to_i64)) (param i64) (result i64)))
)
```

Each concrete lambda with that signature defines a final subtype storing its captured values unboxed (zero-capture lambdas and wrappers have no `$cap` fields):

```wat
(type $clo_lam_0 (sub final $clo_i64_to_i64
  (struct
    (field $code (ref $fn_i64_to_i64))
    (field $cap0 i64))))
```

- **Closure creation:** `struct.new $clo_lam_0` with `(ref.func $lam_0)` followed by captured values. Every lifted closure body function must explicitly declare `(type $fn_sig)` (required for WasmGC iso-recursive type equivalence) and be listed in `(elem declare func ...)`.
- **Inside the lambda body:** Parameter 0 is `$env : (ref $clo_i64_to_i64)`. Captured values are read via `local.get $env`, `ref.cast (ref $clo_lam_0)`, `struct.get $clo_lam_0 $capN`.
- **Closure invocation:** Evaluate the callee expression once into a temporary local `$clo` (preserving left-to-right evaluation order for arbitrary callee expressions), push `(ref.as_non_null (local.get $clo))` as `$env` (argument 0), push non-unit arguments, push `(struct.get $clo_sig $code (ref.as_non_null (local.get $clo)))`, and execute `call_ref $fn_sig` (or `return_call_ref $fn_sig` in tail position). Closure-typed locals (including temporary callee locals) use `(ref null $clo_sig)` with `ref.as_non_null` on read for universal WasmGC validation without requiring definite-initialization proofs across control flow.
- **Direct top-level calls & wrappers:** Calls where the callee is a known `defn` emit `call $fn` / `return_call $fn` directly with zero closure allocation; direct calls to built-ins inline Wasm instructions (or `call $print_char` / `return_call $print_char` in tail position). When a `defn` is used as a first-class value, its synthesized wrapper takes `$env`, ignores it, and forwards to the direct `defn` via `return_call`.

### 5.3 Tail-Call Positions
Tail position propagates into:
- The final expression of a `defn` or `fn` body,
- The final expression of a `let` or `do` block,
- Both the `then` and `else` branches of an `if` in tail position (including the final operand of `and` / `or` via `if` desugaring),
- The inner expression of `(as T expr)` in tail position.

Calls in tail position emit `return_call` (direct) or `return_call_ref` (closure). Because `unit` is consistently elided across all signatures, caller and callee Wasm result types always match in tail position.

### 5.4 WASI Preview 1 I/O & Entrypoint
To keep generated `.wat` standalone-runnable with `wasmtime`, the module imports `wasi_snapshot_preview1.fd_write` and exports a single 1-page linear memory strictly for the I/O scratch buffer (WASI Preview 1 requires linear memory to be exported as `"memory"`):

```wat
(import "wasi_snapshot_preview1" "fd_write"
  (func $fd_write (param i32 i32 i32 i32) (result i32)))
(memory (export "memory") 1)

;; Memory layout:
;;   0..3 : iov.buf = 8
;;   4..7 : iov.len = 1
;;   8    : byte to write
;;   12..15 : nwritten out-param
(func $print_char (param $c i32)
  (i32.store (i32.const 0) (i32.const 8))
  (i32.store (i32.const 4) (i32.const 1))
  (i32.store8 (i32.const 8) (local.get $c))
  (drop (call $fd_write
    (i32.const 1)   ;; stdout
    (i32.const 0)   ;; iovs ptr
    (i32.const 1)   ;; iovs len
    (i32.const 12)  ;; nwritten ptr
  )))

(func (export "_start")
  (call $main))
```

*(Note: Milestone 1 writes a single ASCII byte in `$print_char`; full 1–4 byte UTF-8 encoding of Unicode scalar `char` values can replace the `i32.store8` sequence without changing the Wilo type or ABI.)*

---

## 6. End-to-End Compilation Example

### Wilo Source
```clojure
(defn apply-twice [f x]
  (f (f x)))

(defn print-stars [n]
  (if (> n 0)
    (do
      (print-char \*)
      (print-stars (- n 1)))
    nil))

(defn main []
  (let [offset 2
        add-offset (fn [x] (+ x offset))
        count (apply-twice add-offset 1)]
    (print-stars count)
    (print-char \newline)))
```

### Target WAT Shape (Illustrative)
- `apply-twice` is monomorphized to `$apply_twice_i64` taking `(param $f (ref $clo_i64_to_i64)) (param $x i64) (result i64)`.
- `(fn [x] (+ x offset))` is lifted to `$lam_0` with subtype `$clo_lam_0` capturing `($cap0 i64)`.
- `(print-stars (- n 1))` is in tail position and lowers to `(return_call $print_stars ...)`.
- `main` returns `unit` (0 results) and is invoked by `(func (export "_start"))`.

---

## 7. Verification Strategy

1. **Unit tests per pass:** Lexer/parser roundtrips, HM unification & constraint intersection/error cases, monomorphization specialization, and closure free-variable capture.
2. **End-to-end validation:** Compile `.wilo` test fixtures to `.wat` and execute them via `wasmtime run -W gc=y,function-references=y,tail-call=y <file.wat>` (verifying WasmGC + `tail-call` validation, exit status `0`, and exact stdout output).
3. **Tail-call stress test:** Deep recursion (e.g. 1,000,000 tail-recursive steps) must complete without overflowing the Wasm stack.

---

## 8. Future Milestones (Post RFC-1)

- **RFC-2 (Compound Data):** Tuples, records, algebraic data types (ADTs), and `match` lowered to WasmGC struct hierarchies + `br_on_cast`.
- **RFC-3 (Local Recursion & Sequences):** `letrec` (via mutable closure capture fields), UTF-8 strings `(array i8)`, and immutable vectors/arrays.
- **RFC-4 (Macros):** Compile-time macro expansion system.
