# RFC-1: Wilo Core Language & WasmGC Compiler Architecture (Milestone 1)

- **Status:** Draft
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
- Identifiers allow kebab-case and standard Lisp symbols (e.g. `print-char`, `apply-twice`, `<=`).
- Literals:
  - **Integers:** `42` (polymorphic `Int`, defaults to `i64`), `42i32`, `42i64`
  - **Floats:** `3.14` (polymorphic `Float`, defaults to `f64`), `3.14f32`, `3.14f64`
  - **Booleans:** `true`, `false`
  - **Unit:** `nil`
  - **Characters:** `\a`, `\0`, `\space`, `\newline` (Unicode scalar / ASCII code point stored as `i32`)

### 2.2 Core Forms
```clojure
;; Top-level function definition (mutually recursive across top-level defs; implicit `do` body)
(defn name [x y]
  body...)

;; Optional type annotations on parameters / return type
(defn add [^i32 x ^i32 y] -> i32
  (+ x y))

;; Anonymous closure (implicit `do` body)
(fn [x y]
  body...)

;; Sequential, non-recursive local bindings (implicit `do` body)
(let [a 1
      b (+ a 2)]
  (* a b))

;; Conditional expression (both branches must unify to the same type)
(if cond
  then-expr
  else-expr)

;; Sequencing (evaluates expressions left-to-right; returns the last expression's value)
(do e1 e2 e3)

;; Explicit type ascription
(as i32 42)

;; Function application (multi-argument, not auto-curried)
(f arg1 arg2)
```

### 2.3 Built-in Operations & I/O
- **Arithmetic:** `+`, `-`, `*`, `/` (`Num`), `%` (`Int`)
- **Comparison:** `=`, `!=` (`Eq`), `<`, `<=`, `>`, `>=` (`Ord`)
- **Boolean:** `not` (`bool -> bool`), plus short-circuiting `and` / `or`
- **I/O:** `(print-char c)` of type `(char) -> unit`
- **Entrypoint:** Every executable module defines `(defn main [] ...)` with type `() -> unit`.

---

## 3. Type System

### 3.1 Types
- **Primitives:** `i32`, `i64`, `f32`, `f64`, `bool`, `char`, `unit`
- **Functions:** `(T1, T2, ..., Tn) -> R` (arity is part of the type; functions are not curried)

### 3.2 Constrained Rank-1 Hindley-Milner Inference
Type variables carry an optional built-in constraint:

| Constraint | Satisfied By | Default (when unconstrained) |
| :--- | :--- | :--- |
| `None` | Any type | *(compile error if still unresolved at monomorphization)* |
| `Num` | `i32`, `i64`, `f32`, `f64` | `i64` |
| `Int` | `i32`, `i64` | `i64` |
| `Float` | `f32`, `f64` | `f64` |
| `Eq` | `i32`, `i64`, `f32`, `f64`, `bool`, `char`, `unit` | `i64` *(only if also constrained by `Num`/`Int`)* |
| `Ord` | `i32`, `i64`, `f32`, `f64`, `char` | `i64` *(only if also constrained by `Num`/`Int`)* |

- **Unification:** Unifying two constrained type variables intersects their constraint sets (e.g. `Num ∩ Int = Int`; `Int ∩ Float` is a type error). Unifying a constrained type variable with a concrete type checks membership.
- **Generalization:** `defn` bindings generalize free type variables while preserving their constraints (e.g. `(defn add [x y] (+ x y))` infers `forall 'a: Num. ('a, 'a) -> 'a`).
- **Mutual Recursion & Polymorphism:** Top-level definitions are grouped into strongly connected components (SCCs) in dependency order. Within an SCC, recursive references share monomorphic inference variables (standard HM—polymorphic recursion is rejected). After solving an SCC, its bindings are generalized for downstream callers.
- **Defaulting:** During monomorphization from `main`, any remaining unconstrained numeric type variables default (`Int`/`Num` -> `i64`, `Float` -> `f64`). Any other ambiguous type variable is a compile error.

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
2. **Typecheck:** Resolve names, compute top-level SCCs, run constrained HM inference, validate `main : () -> unit`, and attach resolved types/schemes to AST nodes.
3. **Monomorphize & Closure Lift:**
   - Starting from `main`, walk reachable expressions and specialize every polymorphic `defn` call for each concrete argument/return type tuple.
   - Compute free variables for every `fn` expression, lift each lambda body to a top-level concrete Wasm function, and record its closure subtype layout.
   - When a top-level `defn` is used as a first-class value (not directly called), synthesize a zero-capture closure wrapper for it.
4. **Emit WAT:** Emit WASI imports, 1-page scratch memory, WasmGC `rec` type definitions and closure subtypes, `(elem declare func ...)`, lifted/monomorphized functions, `_start` wrapper, and the `print-char` shim.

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
- Evaluating a `unit`-typed expression executes its side effects and leaves 0 values on the Wasm operand stack.
- `nil` emits no instructions.

### 5.2 Closures (Unboxed WasmGC Subtyping)
Each distinct concrete closure signature `(T1, ..., Tn) -> R` emits a mutually recursive `rec` group pairing a base closure struct with its typed function signature:

```wat
(rec
  (type $clo_i64_to_i64 (sub (struct (field $code (ref $fn_i64_to_i64)))))
  (type $fn_i64_to_i64 (func (param (ref $clo_i64_to_i64)) (param i64) (result i64)))
)
```

Each concrete lambda with that signature defines a final subtype storing its captured values unboxed:

```wat
(type $clo_lam_0 (sub final $clo_i64_to_i64
  (struct
    (field $code (ref $fn_i64_to_i64))
    (field $cap0 i64))))
```

- **Closure creation:** `struct.new $clo_lam_0` with `(ref.func $lam_0)` followed by captured values. Every function referenced via `ref.func` is declared in `(elem declare func ...)`.
- **Inside the lambda body:** Parameter 0 is `$env : (ref $clo_i64_to_i64)`. Captured values are read via `local.get $env`, `ref.cast (ref $clo_lam_0)`, `struct.get $clo_lam_0 $capN`.
- **Closure invocation:** Push `$clo`, push non-unit arguments, push `(struct.get $clo_sig $code (local.get $clo))`, and execute `call_ref $fn_sig` (or `return_call_ref $fn_sig` in tail position).
- **Direct top-level calls:** Calls where the callee is a known `defn` emit `call $fn` / `return_call $fn` directly with zero closure allocation.

### 5.3 Tail-Call Positions
Tail position propagates into:
- The final expression of a `defn` or `fn` body,
- The final expression of a `let` or `do` block,
- Both the `then` and `else` branches of an `if` in tail position.

Calls in tail position emit `return_call` (direct) or `return_call_ref` (closure). Because `unit` is consistently elided across all signatures, caller and callee Wasm result types always match in tail position.

### 5.4 WASI Preview 1 I/O & Entrypoint
To keep generated `.wat` standalone-runnable with `wasmtime`, the module imports `wasi_snapshot_preview1.fd_write` and declares a single 1-page linear memory strictly for the I/O scratch buffer:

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

(defn print-digits [n]
  (if (> n 0)
    (do
      (print-char \*)
      (print-digits (- n 1)))
    nil))

(defn main []
  (let [offset 2
        add-offset (fn [x] (+ x offset))
        count (apply-twice add-offset 1)]
    (print-digits count)
    (print-char \newline)))
```

### Target WAT Shape (Illustrative)
- `apply-twice` is monomorphized to `$apply_twice_i64` taking `(param $f (ref $clo_i64_to_i64)) (param $x i64) (result i64)`.
- `(fn [x] (+ x offset))` is lifted to `$lam_0` with subtype `$clo_lam_0` capturing `($cap0 i64)`.
- `(print-digits (- n 1))` is in tail position and lowers to `(return_call $print_digits ...)`.
- `main` returns `unit` (0 results) and is invoked by `(func (export "_start"))`.

---

## 7. Verification Strategy

1. **Unit tests per pass:** Lexer/parser roundtrips, HM unification & constraint intersection/error cases, monomorphization specialization, and closure free-variable capture.
2. **End-to-end validation:** Compile `.wilo` test fixtures to `.wat` and execute them via `wasmtime` (verifying WasmGC + `tail-call` validation, exit status `0`, and exact stdout output).
3. **Tail-call stress test:** Deep recursion (e.g. 1,000,000 tail-recursive steps) must complete without overflowing the Wasm stack.

---

## 8. Future Milestones (Post RFC-1)

- **RFC-2 (Compound Data):** Tuples, records, algebraic data types (ADTs), and `match` lowered to WasmGC struct hierarchies + `br_on_cast`.
- **RFC-3 (Local Recursion & Sequences):** `letrec` (via mutable closure capture fields), UTF-8 strings `(array i8)`, and immutable vectors/arrays.
- **RFC-4 (Macros):** Compile-time macro expansion system.
