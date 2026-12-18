# RFC-3: Local Recursion (`letrec`), UTF-8 Strings (`str`), and Immutable Arrays (`(array T)`)

- **Status:** Implemented
- **Date:** 2026-12-17
- **Depends on:** RFC-1 (`docs/rfcs/rfc-1.md`), RFC-2 (`docs/rfcs/rfc-2.md`)
- **Target:** WebAssembly Text Format (`.wat`) with WasmGC (`rec`, `struct`, `array`, `data`) + `tail-call`, executed via `wasmtime`

---

## 1. Summary

RFC-3 extends Wilo's purely immutable core with three foundational capabilities needed for real-world programs and benchmarks:

1. **Local mutual recursion (`letrec`)** for lexically scoped recursive and mutually recursive closures, lowered via two-phase WasmGC closure allocation and capture backpatching.
2. **Immutable UTF-8 strings (`str`)** with double-quoted literals, `Eq`/`Ord` comparisons, `match` literal patterns, slicing/concatenation, and chunked WASI stdout printing (`print-str`, `println`), backed by WasmGC `(array (mut i8))` and passive data segments.
3. **Immutable unboxed arrays (`(array T)`)** providing O(1) indexed lookup, O(n) single-allocation construction via `array-init`, and functional copy-on-write updates (`array-set`, `array-push`, `array-slice`, `array-concat`), backed by monomorphized WasmGC `(array (mut W))` types inside the unified module `rec` group.

### Goals (Milestone 3)
- Lexically scoped recursive and mutually recursive closures via `(letrec [f (fn [...] ...) ...] body...)`.
- UTF-8 string literals (`"..."`) with standard escape sequences, deduplicated into passive Wasm data segments and initialized once at module startup.
- Built-in `str` type participating in `Eq`, `Ord`, and `match` literal patterns, plus `str-len`, `str-byte-at`, `str-concat`, `str-slice`, `print-str`, and `println`.
- Polymorphic immutable `(array T)` type with `(array e0 e1 ...)` literal construction, `array-make`, `array-init`, `array-len`, `array-get`, `array-set`, `array-slice`, `array-concat`, and `array-push`.
- Zero boxing for primitive array elements (`i32`, `i64`, `f32`, `f64`, `bool`, `char`), safe `ref.as_non_null` handling for GC-reference array elements, and continued zero-sized `unit` elision for `(array unit)`.
- Full integration with RFC-2's unified module `(rec ...)` group so recursive types containing arrays or strings (e.g. AST/JSON trees) validate directly in WasmGC.

### Non-Goals (Deferred to Future RFCs)
- Arbitrary non-lambda value recursion in `letrec` (e.g. cyclic data knots).
- Structural `Eq`/`Ord` derivation for `(array T)` (deferred alongside tuple/record/ADT derivation; `str` supports `Eq`/`Ord` in Milestone 3).
- Mutable user-facing arrays, transient builders, or linear types.
- Persistent structural-sharing collections (HAMT maps, RRB-tree vectors—buildable in Wilo on top of `(array T)` + `deftype` in a future stdlib RFC).
- Unicode grapheme/normalization libraries, regex, or general `printf`-style string formatting.
- Compile-time macro expansion (RFC-4).

---

## 2. Language Surface

### 2.1 Local Recursion (`letrec`)

`letrec` introduces one or more mutually recursive local function bindings whose names are all in scope across every binding's initializer and the implicit `do` body:

```clojure
(defn main []
  (let [step 1]
    (letrec [even? (fn [n]
                     (if (= n 0)
                       true
                       (odd? (- n step))))
             odd?  (fn [n]
                     (if (= n 0)
                       false
                       (even? (- n step))))]
      (assert (even? 10))
      (assert (odd? 9)))))
```

- **Syntax:** `(letrec [name1 (fn [...] ...) ^Type name2 (fn [...] ...) ...] body...)`
- **Lambda-only RHS rule:** Every binding initializer in `letrec` must syntactically be a `(fn [...] ...)` form. Because Wilo is strict (call-by-value), restricting `letrec` to closures guarantees that every recursive reference is safely initialized before any body can execute. Non-lambda initializers are rejected at parse time.
- **Unique binding names:** Duplicate binding names within the same `letrec` binding vector are a compile error (unlike sequential `let`, where later bindings may shadow earlier ones).
- **Type annotations:** Optional `^Type` annotations on binding names behave identically to `let`.
- **Tail calls:** Tail position propagates into the final expression of the `letrec` body and into the final expression of each bound lambda's body.

### 2.2 UTF-8 Strings (`str`)

String literals are double-quoted UTF-8 sequences:

```clojure
(defn greet [name]
  (str-concat "Hello, " (str-concat name "!")))

(defn main []
  (println (greet "Wilo")))
```

- **Lexical rules & escapes:**
  - Delimited by `"` ... `"`. Source bytes must be valid UTF-8.
  - Escape sequences: `\"` (quote), `\\` (backslash), `\n` (LF), `\r` (CR), `\t` (TAB), `\0` (NUL), and `\u{X...}` (1–6 hex digits specifying a valid Unicode scalar value, encoded as 1–4 UTF-8 bytes).
  - Unterminated strings and invalid escape sequences are lexer errors.
- **Type syntax:** `str` (built-in type name; cannot be redefined by `defrecord`/`deftype`).
- **Indexing & length semantics:** All lengths and indices use `i64` (matching Wilo's default integer type) and operate on UTF-8 byte offsets. Out-of-bounds indices trap via Wasm `unreachable`.
- **Comparisons:** `str` satisfies both `Eq` (`=`, `!=`) and `Ord` (`<`, `<=`, `>`, `>=`), using content equality and unsigned lexicographical byte order (which matches Unicode code-point order for valid UTF-8).
- **Pattern matching:** String literals may appear in `match` patterns (including nested inside tuples, records, and ADTs). Because the domain of `str` is infinite, `match` exhaustiveness requires a catch-all arm (`_` or variable).

```clojure
(defn classify [s]
  (match s
    ["ok" 0]
    ["err" 1]
    [_ 2]))
```

- **Built-in `str` operations:**

| Built-in | Type | Semantics |
| :--- | :--- | :--- |
| `str-len` | `(fn [str] i64)` | Byte length of `s` |
| `str-byte-at` | `(fn [str i64] i32)` | Unsigned byte (`0..255`) at byte index `i`; traps if `i < 0` or `i >= len` |
| `str-concat` | `(fn [str str] str)` | Returns a new string concatenating `a` and `b` |
| `str-slice` | `(fn [str i64 i64] str)` | Returns a new string for byte range `[start, end)`; traps if `start < 0`, `end < start`, `end > len`, or `start`/`end` is not on a UTF-8 character boundary (use `bytes-slice` for arbitrary byte ranges) |
| `print-str` | `(fn [str] unit)` | Writes all UTF-8 bytes of `s` to stdout |
| `println` | `(fn [str] unit)` | Writes `s` followed by `\n` to stdout |

### 2.3 Immutable Arrays (`(array T)`)

Arrays are homogeneous, fixed-length, purely immutable sequences with O(1) indexed access:

```clojure
(defn dot [a b]
  (let [n (array-len a)]
    (assert (= n (array-len b)))
    (letrec [loop (fn [i acc]
                    (if (= i n)
                      acc
                      (loop (+ i 1)
                            (+ acc (* (array-get a i) (array-get b i))))))]
      (loop 0 0))))

(defn main []
  (let [xs (array 1 2 3 4)
        ys (array-init 4 (fn [i] (* (+ i 1) 10)))
        zs (array-set ys 0 99)]
    (assert (= (dot xs ys) 300))
    (assert (= (array-get ys 0) 10))
    (assert (= (array-get zs 0) 99))))
```

- **Type syntax:** `(array T)` (e.g. `(array i64)`, `(array f64)`, `(array (tuple i64 str))`).
- **Literal construction form:** `(array e0 e1 ...)` is a variadic special form:
  - Evaluates elements left-to-right and unifies all element types to a common `T`, yielding `(array T)`.
  - Empty `(array)` yields `(array 'a)` for a fresh unconstrained type variable `'a` (resolved from context or explicit ascription `(as (array i64) (array))`).
- **Built-in `array` operations:**

| Built-in | Type | Semantics |
| :--- | :--- | :--- |
| `array-make` | `forall a. (fn [i64 a] (array a))` | Allocates array of length `n` filled with `val`; traps if `n < 0` or `n > i32::MAX` |
| `array-init` | `forall a. (fn [i64 (fn [i64] a)] (array a))` | Allocates array of length `n` and sets index `i` to `(f i)` for `i = 0..n-1` in order; traps if `n < 0` or `n > i32::MAX` |
| `array-len` | `forall a. (fn [(array a)] i64)` | Returns element count as `i64` |
| `array-get` | `forall a. (fn [(array a) i64] a)` | O(1) element read at index `i`; traps if `i < 0` or `i >= len` |
| `array-set` | `forall a. (fn [(array a) i64 a] (array a))` | Returns a new array identical to `a` with index `i` replaced by `val`; traps on invalid `i` |
| `array-slice` | `forall a. (fn [(array a) i64 i64] (array a))` | Returns a new array for range `[start, end)`; traps if `start < 0`, `end < start`, or `end > len` |
| `array-concat` | `forall a. (fn [(array a) (array a)] (array a))` | Returns a new array concatenating `a` and `b` |
| `array-push` | `forall a. (fn [(array a) a] (array a))` | Returns a new array with `val` appended at the end |

All built-in `str` and `array` functions are first-class values (synthesizing monomorphized zero-capture closure wrappers when passed as arguments, consistent with RFC-1).

### 2.4 Reserved Words Update

- Additional reserved special forms in call-head position: `letrec`, `array`.
- Additional reserved built-in type names: `str`, `array`.
- Additional built-in value names (cannot be redefined by top-level `defn`): `str-len`, `str-byte-at`, `str-concat`, `str-slice`, `print-str`, `println`, `array-make`, `array-init`, `array-len`, `array-get`, `array-set`, `array-slice`, `array-concat`, `array-push`.

---

## 3. Type System Extensions

### 3.1 New Types
- `Type::Prim(PrimType::Str)` (or dedicated `Type::Str`): primitive-like built-in type `str`.
- `Type::Array(Box<Type>)`: parameterized immutable array type `(array T)` (unifies elementwise: `(array T1) ~ (array T2)` iff `T1 ~ T2`).

### 3.2 Constraints
- `str` satisfies `Eq` and `Ord` (added to `MASK_ORD` and `MASK_EQ` in `src/types.rs`), and does **not** satisfy `Num`, `Int`, or `Float`.
- `(array T)` satisfies only `Any` (`Constraint::Any`); unifying `(array T)` with `Num`/`Int`/`Float`/`Ord`/`Eq` is a type error.

### 3.3 Typing `letrec`
1. Verify all binding names in the `letrec` vector are distinct.
2. For each binding `(name, opt_ty_ann, fn_rhs)`:
   - Lower `opt_ty_ann` if present, otherwise allocate a fresh unconstrained `Type::Var` (`Constraint::Any`).
   - Insert `name -> Local(ty)` into the extended local scope.
3. With all `letrec` bindings in scope, typecheck each `(fn [...] ...)` RHS and unify its inferred function type with the corresponding binding type.
4. Typecheck the `letrec` body expressions sequentially in the extended scope; the type of the `letrec` expression is the type of its last body expression.
5. Consistent with Milestone 1 `let`, `letrec` bindings are **monomorphic** (no `letrec`-polymorphism), preserving Rank-1 HM and guaranteed monomorphization termination.

---

## 4. Monomorphization & WasmGC Lowering

### 4.1 Unified Module `rec` Group

Extend RFC-2's single module-level `(rec ...)` group so recursive types involving strings and arrays (such as `(deftype Json ... (JStr str) (JArr (array Json)))`) validate cleanly:

1. Closure base structs (`$clo_N`) and closure function signatures (`$fn_N`)
2. Built-in string type: `(type $str (array (mut i8)))`
3. Monomorphized array types:
   - Non-`unit` element types: `(type $arr_K (array (mut <elem_storage_type>)))`
   - Zero-sized `unit` elements: `(type $arr_unit (struct (field $len i32)))`
4. Tuple structs (`$tup_K`), record structs (`$rec_R`), ADT base structs (`$adt_A`), ADT variant subtypes (`$adt_A_vJ`), and closure subtypes (`$clo_sub_M`).

All GC-reference locals (including `str` and `(array T)`) continue using `(ref null $T)` with `ref.as_non_null` on read for universal WasmGC validation.

### 4.2 Why `(array (mut ...))` for Purely Immutable Types?

WasmGC's `array.copy` and `array.set` instructions require the destination array's element field to be `(mut ...)`. Declaring `$str` as `(array (mut i8))` and `$arr_K` as `(array (mut W))` allows compiler-generated constructors (`str-concat`, `str-slice`, `array-init`, `array-set`, `array-slice`, `array-concat`, `array-push`) to allocate once and populate in O(n) using `array.copy`/`array.set`, while Wilo's type system exposes **no mutation primitives** to user code—preserving observable pure immutability.

### 4.3 Defaultability of GC-Reference Array Elements

In WasmGC, `array.new_default $arr_K` validates only if the element storage type is defaultable. Primitive types (`i32`, `i64`, `f32`, `f64`) are defaultable, whereas non-nullable `(ref $T)` is not. Therefore:

| Concrete Element Type `T` | WasmGC Array Element Storage | Read (`array-get`) |
| :--- | :--- | :--- |
| `i32`, `bool`, `char` | `(mut i32)` | `array.get $arr_K` |
| `i64` | `(mut i64)` | `array.get $arr_K` |
| `f32` | `(mut f32)` | `array.get $arr_K` |
| `f64` | `(mut f64)` | `array.get $arr_K` |
| Any GC ref (`str`, closure, tuple, record, ADT, nested array) | `(mut (ref null $R))` | `array.get $arr_K` + `ref.as_non_null` |
| `unit` | Elided (`(struct (field $len i32))`) | Bounds check only (0 stack values) |

Because every slot of a newly allocated array is populated before the array reference is returned to user code, `ref.as_non_null` on read is statically guaranteed never to fail.

### 4.4 Lowering `letrec` (Two-Phase Allocate + Backpatch)

Consider `(letrec [f0 lam0 f1 lam1 ...] body...)`:

1. **Free-variable partition:** For each `lam_i`, partition its free variables into:
   - **Self reference (`f_i`):** Does **not** require a capture field! Inside `lam_i`, references to `f_i` simply emit `local.get $env` (already typed `(ref $clo_S_i)`).
   - **Sibling `letrec` references (`f_m`, `m != i`):** Emitted as **mutable nullable** capture fields `(field $capJ (mut (ref null $clo_S_m)))` on `$clo_sub_i`.
   - **Outer captures:** Emitted as ordinary immutable capture fields `(field $capK W)` on `$clo_sub_i`.
2. **Phase 1 — Allocate:** For each binding `i`:
   - Evaluate outer captures, push `(ref.null $clo_S_m)` for each sibling `letrec` capture field, and execute `struct.new $clo_sub_i`.
   - Store the resulting closure in local `$l_i : (ref null $clo_S_i)`.
3. **Phase 2 — Backpatch:** For each binding `i` and each sibling capture field `$capJ` targeting binding `m`:
   ```wat
   (struct.set $clo_sub_i $capJ
     (ref.cast (ref $clo_sub_i) (ref.as_non_null (local.get $l_i)))
     (local.get $l_m))
   ```
4. **Phase 3 — Body:** Lower `body...` with `$l_0 .. $l_{k-1}` in scope. Inside any `lam_i`, reading a sibling capture field emits `struct.get $clo_sub_i $capJ` followed by `ref.as_non_null` (guaranteed non-null since Phase 2 completes before Phase 3 begins).

*(Note: A single self-recursive `(letrec [loop (fn [...] ...)] ...)` has zero sibling captures, requires zero mutable struct fields, and allocates with zero backpatch instructions—making idiomatic local tail-recursive loops completely zero-overhead!)*

### 4.5 Lowering UTF-8 Strings & Passive Data Segments

- **Interning & startup initialization:**
  - All string literals reachable from `main` are deduplicated into `module.string_literals: Vec<Vec<u8>>`.
  - For each literal `i`, emit:
    - Passive data segment: `(data $str_lit_i "<escaped bytes>")`
    - Module global: `(global $g_str_i (mut (ref null $str)) (ref.null $str))`
  - Inside `(func (export "_start"))`, before `(call $main)`, initialize each string global once:
    ```wat
    (global.set $g_str_i
      (array.new_data $str $str_lit_i (i32.const 0) (i32.const <byte_len>)))
    ```
  - Evaluating string literal `i` emits `(ref.as_non_null (global.get $g_str_i))`—zero allocation per evaluation, and `ref.eq` fast-path hits for repeated identical literals.
- **Runtime helpers (emitted when used):**
  - `$str_eq (param $a (ref $str)) (param $b (ref $str)) (result i32)`: fast-path `ref.eq` -> `1`; length mismatch -> `0`; byte loop with `array.get_u $str`.
  - `$str_cmp (param $a (ref $str)) (param $b (ref $str)) (result i32)`: fast-path `ref.eq` -> `0`; unsigned byte loop returning `-1`, `0`, or `1` (used by `<`, `<=`, `>`, `>=`).
  - `$str_concat`, `$str_slice`, `$str_byte_at`: bounds checks (and O(1) UTF-8 boundary checks for `$str_slice`) trapping via `unreachable`; `array.new_default $str` + `array.copy $str $str`.
  - `$print_str (param $s (ref $str))`: copies UTF-8 bytes in chunks (up to 65,472 bytes per chunk, using scratch linear memory `64..65535` so `0..63` remains untouched) and invokes WASI `$fd_write` per chunk. `$println` calls `$print_str` followed by `(call $print_char (i32.const 10))`.
- **String `match` patterns:** Lower to `(call $str_eq (ref.as_non_null (local.get $target)) (ref.as_non_null (global.get $g_str_i)))` + `i32.eqz` + `br_if $arm_fail_k`.

### 4.6 Lowering Monomorphized Array Operations

For each concrete array type `(array T)` instantiated during monomorphization:
- **Bounds validation helper rule:** Any `i64` index or length `v` is checked against `[0, len)` (or `[0, i32::MAX]` for lengths) in `i64` arithmetic *before* `i32.wrap_i64`, trapping via `unreachable` on negative values or 32-bit truncation overflow.
- **`(array e0 ... ek)`:**
  - Non-`unit`: evaluate `e0 .. ek` left-to-right and emit `array.new_fixed $arr_K <k>`.
  - `unit`: evaluate `e0 .. ek` left-to-right for side effects and emit `(struct.new $arr_unit (i32.const <k>))`.
- **`array-make`:** check `0 <= n <= i32::MAX`, emit `array.new $arr_K` (or `struct.new $arr_unit` for `unit`).
- **`array-init`:** check `0 <= n <= i32::MAX`, allocate `(array.new_default $arr_K (i32.wrap_i64 n))`, loop `i = 0..n-1` calling the closure `f` with `i` and storing via `array.set $arr_K`. (For `(array unit)`, loop calling `f` for side effects and return `(struct.new $arr_unit (i32.wrap_i64 n))`.)
- **`array-len`:** `(i64.extend_i32_u (array.len ...))` (or `struct.get $arr_unit $len`).
- **`array-get`:** bounds-check `0 <= idx < len`, emit `array.get $arr_K` (+ `ref.as_non_null` for GC-ref elements; no-op for `unit`).
- **`array-set`, `array-slice`, `array-concat`, `array-push`:** bounds-check, allocate destination with `array.new_default $arr_K`, copy ranges with `array.copy $arr_K $arr_K`, and write updated/pushed element with `array.set $arr_K`.

---

## 5. End-to-End Example

```clojure
(defn prefix-sums [xs]
  (let [n (array-len xs)]
    (letrec [build (fn [i running acc]
                     (if (= i n)
                       acc
                       (let [next (+ running (array-get xs i))]
                         (build (+ i 1) next (array-push acc next)))))]
      (build 0 0 (as (array i64) (array))))))

(defn main []
  (let [nums (array-init 5 (fn [i] (+ i 1)))
        sums (prefix-sums nums)
        label (match (str-concat "sum=" "15")
                ["sum=15" "OK"]
                [_ "BAD"])]
    (assert (= (array-get sums 4) 15))
    (assert (= (array-len sums) 5))
    (assert (< "alpha" "beta"))
    (println label)))
```

---

## 6. Verification Strategy

1. **Unit & compile-error tests:**
   - `letrec`: rejects non-lambda RHS, rejects duplicate binding names, infers mutually recursive closure types.
   - `str`: escape parsing (`\"`, `\\`, `\n`, `\t`, `\0`, `\u{...}`), unterminated/invalid escape errors, `Eq`/`Ord` allowed, `Num`/`Int`/`Float` rejected, non-exhaustive `match` on `str` rejected.
   - `array`: element type unification, mismatched element types rejected, empty `(array)` resolved from context vs. ambiguous error, `Eq`/`Ord` on `(array T)` rejected.
2. **Wasmtime end-to-end tests (`wasmtime run -W gc=y,function-references=y,tail-call=y`):**
   - Self-recursive `letrec` (including 1,000,000-iteration local tail-recursive loop verifying `return_call_ref` without stack overflow) and mutually recursive `letrec` (`even?`/`odd?`) capturing outer variables.
   - UTF-8 strings: ASCII + multibyte UTF-8 (`\u{1F600}`, Korean/Japanese text), `str-len`, `str-byte-at`, `str-concat`, `str-slice`, `=`/`!=`/`<`/`<=`/`>`/`>=`, `match` on string literals, `print-str`/`println` (including strings > 64 KiB testing chunked stdout output), and out-of-bounds trapping.
   - Immutable arrays: primitive arrays (`i64`, `f64`, `bool`, `char`), GC-ref arrays (`(array str)`, `(array (tuple i64 i64))`, nested `(array (array i64))`, recursive ADT containing `(array ...)`), `(array unit)` side-effect ordering, immutability check after `array-set`/`array-push`, `array-init` O(n) build, `array-slice`/`array-concat`, first-class array/str built-in wrappers, and out-of-bounds trapping.
   - Benchmark readiness test: an array-based workload (e.g., Sieve of Eratosthenes or matrix dot product) timed with `clock-ns` and verified with `assert`.

---

## 7. Future Milestones (Post RFC-3)

- **RFC-4 (Macros):** Compile-time hygienic/syntactic macro expansion system.
- **Standard Library & Benchmark Suite:** Bitwise/math primitives (`sqrt`, bitwise ops, numeric conversions), persistent collections built on `(array T)` + `deftype`, and a Luau-style `bench/` regression suite.
