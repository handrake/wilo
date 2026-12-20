# Known Issues

A live register of verified compiler bugs, runtime limitations, and specification discrepancies in Wilo. Structure inspired by [known-issues.md/issues](https://known-issues.md/issues): numbered entries, crisp summaries, explicit repros, and workarounds first.

- **Baseline:** `origin/main` (`c75b507`; compiler/runtime behavior verified on `5255d75`, with only RFC-11 docs added since)
- **Last Updated:** 2026-12-19
- **Status values:** `open` (verified, unresolved) · `spec-mismatch` (matches one RFC, conflicts with another) · `resolved` (fixed; remove or move to changelog)

---

## Register

| ID | Issue | Summary | Severity | Status | Component |
| :--- | :--- | :--- | :---: | :---: | :--- |
| `#001` | [Duplicate recursive array types](#001-duplicate-recursive-array-types) | Interning `(array T)` before `T` registers two distinct WasmGC array types for the same element | High | `resolved` | `lower/registry` |
| `#002` | [Non-regular recursive generic types](#002-non-regular-recursive-generic-types) | Growing type arguments in recursive `deftype`/`defrecord` overflow the compiler stack | High | `resolved` | `typecheck`, `lower/registry` |
| `#003` | [Macro hygiene excludes `_` binders](#003-macro-hygiene-excludes-_-binders) | Template-introduced `_` in `let`, `fn`, `letrec`, and `defn` params captures caller's `_` | Medium | `resolved` | `macro_expand` |
| `#004` | [Unchecked WASI `fd_write` output](#004-unchecked-wasi-fd_write-output) | Stdout helpers drop `errno` and ignore `nwritten`, risking silent data loss on partial writes | Medium | `open` | `emit_wat/runtime` |
| `#005` | [`str-slice` breaks UTF-8 invariant](#005-str-slice-breaks-utf-8-invariant) | Byte-indexed slicing can split a multi-byte UTF-8 scalar value, contradicting RFC-8's `str` contract | Low | `resolved` | `emit_wat/runtime`, `RFC-3`/`RFC-8` |

*Entries are ordered by recommended fix priority (highest practical impact first).*

---

## #001: Duplicate recursive array types

- **Status:** `resolved` (fixed by re-checking `self.array_intern` after `self.to_wasm_type(elem)?`)
- **Severity:** High
- **Component:** `lower/registry` (`src/lower/registry.rs`, lines 62–80)
- **Verified:** Reproduced via `wilo build` + `wasmtime` (`5255d75`)

### The pattern

`Lowerer::intern_array_target` checks `self.array_intern`, recursively calls `self.to_wasm_type(elem)`, and then unconditionally allocates a new `ArrayId` and inserts it without re-checking the cache.

When `elem` is a recursive type referencing `(array elem)` and the array is lowered *before* the enclosing type, the recursive call registers `$arr_0` while lowering `elem`. Upon return, the outer call allocates a duplicate `$arr_1` and **overwrites** the `array_intern` entry with `$arr_1`. Because WasmGC treats distinct positions in a `rec` group as distinct types, constructor fields holding `$arr_0` fail validation against array values typed `$arr_1`.

Sibling interners are unaffected: `intern_tuple`, `intern_record`, and `intern_adt` insert placeholders *before* recursing, and `intern_closure_sig` converts parameter/return types *before* querying `sig_intern`.

### Reproduction

```clojure
(deftype Json
  (JInt i64)
  (JArr (array Json)))

(defn main []
  (let [xs (array (JInt 1))
        doc (JArr xs)]
    nil))
```

`wilo build` exits `0`, emitting both `$arr_0` and `$arr_1` as `(array (mut (ref null $adt_0)))` while `JArr` expects `(ref $arr_0)` and `(array (JInt 1))` emits `array.new_fixed $arr_1 1`. Running in `wasmtime` fails validation:

```text
Invalid input WebAssembly code: type mismatch: expected (ref $type), found (ref $type)
```

*(Existing `Json` tests in `tests/sequences.rs` avoid this because they lower the `JArr` constructor before the inner `(array ...)`.)*

### Workaround

Ensure the enclosing ADT/record constructor is lowered before constructing the bare array literal (for example, inline `(JArr (array (JInt 1)))` instead of binding `xs` first).

### Fix direction

Re-check `self.array_intern.get(elem)` immediately after `self.to_wasm_type(elem)?` and return the existing `ArrayId` if present. Add a regression test in `tests/sequences.rs` covering `let [xs (array (JInt 1)) doc (JArr xs)]` and the analogous `defrecord` case.

---

## #002: Non-regular recursive generic types

- **Status:** `resolved` (rejected in `typecheck` via type-SCC non-growing argument check; bounded by `MAX_TYPE_EXPANSION_DEPTH` in `lower/registry`)
- **Severity:** High
- **Component:** `typecheck`, `lower/registry` (`src/lower/registry.rs`, lines 117–205)
- **Verified:** Reproduced via `wilo build` (`5255d75`)

### The pattern

`intern_adt` and `intern_record` memoize instantiations by `(name, type_args)` and eagerly intern every variant/field even if unused. This terminates for regular recursive types (such as `List [a] -> Cons a (List a)`), but loops indefinitely when a recursive reference grows a type argument (directly or through mutual recursion across `deftype`/`defrecord`).

### Reproduction

```clojure
(deftype Nest [a]
  (Leaf a)
  (More (Nest (array a))))

(defn main []
  (let [x (Leaf 1i64)]
    nil))
```

The same failure occurs for `defrecord`:

```clojure
(defrecord R [a]
  [^ (R (array a)) next])

(defn main []
  (let [f (fn [^ (R i64) x] nil)]
    nil))
```

Both abort `wilo build` with:

```text
thread 'main' has overflowed its stack
fatal runtime error: stack overflow, aborting
```

### Workaround

Avoid non-regular recursive generic types (keep recursive type arguments identical to the declared parameters, or factor the indirection into a monomorphic type).

### Fix direction

1. Add a monomorphization recursion/nesting depth (or per-type instantiation) cap in `src/lower/registry.rs` that returns a structured `CompileError` instead of overflowing the stack. This safely covers direct and mutual recursion across ADTs, records, tuples, arrays, and closures.
2. Optionally add an early check in `src/typecheck/` for type SCCs. Note that **parameter-permuting** recursion without wrapping constructors—e.g. `(deftype Alt [a b] (Stop) (Step a (Alt b a)))`—has finitely many instantiations and currently compiles and runs cleanly; only reject non-variable (growing) recursive arguments if preserving such types is desired.

---

## #003: Macro hygiene excludes `_` binders

- **Status:** `resolved` (removed `&& name != "_"` from `maybe_rename_binder`; `match` wildcards remain unrenamed in `hygiene_pattern`)
- **Severity:** Medium
- **Component:** `macro_expand` (`src/macro_expand.rs`, lines 851–866; `src/typecheck/infer.rs`, lines 799–930)
- **Verified:** Reproduced via `wilo expand` / `wilo run` (`5255d75`)

### The pattern

`Expander::maybe_rename_binder` skips hygiene renaming when `name == "_"`. In Wilo, however, `_` is only a non-binding wildcard inside `match` patterns (and `defmacro` syntax patterns). In `let`, `letrec`, `fn`, and `defn` parameter lists, `_` is inserted into the lexical environment as an ordinary variable.

Consequently, a macro introducing `_` as a local binder or parameter captures a caller's `_` passed as an argument.

### Reproduction

```clojure
(defmacro example [x]
  (let [_ 100] x))

(defn main []
  (let [_ 42]
    (print-i64 (example _))))
```

`wilo expand` leaves both `_` identifiers unrenamed:

```clojure
(defn main [] (let [_ 42] (print-i64 (let [_ 100] _))))
```

- `let`: prints `100` instead of `42`.
- `fn` (`((fn [_] x) 100)`): prints `100` instead of `42`.
- `letrec` (`(letrec [_ (fn [] 100)] x)`): fails typechecking with `type mismatch: expected i64, found (fn [] 't3)`.

### Workaround

Do not read `_` as a value expression at macro call sites, or use a named discard binder (e.g. `_ignored`) inside macro templates so hygiene renames it.

### Fix direction

Remove `&& name != "_"` from `maybe_rename_binder`. `match` patterns are handled separately by `hygiene_pattern` (line 894), which still leaves `_`, `true`, `false`, and `nil` untouched. Template-introduced references to `_` (same hygiene mark) remain linked to their renamed binder, while caller `_` bindings stay distinct.

*(Separate language-design option: if Wilo later adopts `_` as a true non-binding discard wildcard in `let`/`fn`/`letrec`/`defn`—allowing duplicate `_` parameters and disallowing `_` in expression position—track that in an RFC.)*

---

## #004: Unchecked WASI `fd_write` output

- **Status:** `open`
- **Severity:** Medium
- **Component:** `emit_wat/runtime` (`src/emit_wat/wat/string_helpers.wat`, lines 87–116; `src/emit_wat/wat/runtime_shims.wat`, lines 26–32 and 63–69)
- **Verified:** Code inspection (`5255d75`)

### The pattern

All three stdout shims (`$print_str`, `$print_char`, `$print_i64`) call `wasi_snapshot_preview1.fd_write`, immediately `(drop ...)` the returned `errno`, and never read `nwritten` written to scratch address `12`. In `$print_str`, the loop advances `$off` by the full requested `$chunk` length (up to `65,472` bytes).

If a host runtime performs a partial (short) write or returns a write error (e.g. broken pipe or full non-blocking pipe buffer), the unwritten tail is silently dropped.

### Reproduction

No deterministic repro on normal buffered terminal output; triggered when the WASI host returns `nwritten < iov.len` or `errno != 0` on `fd 1` (most likely with large `print-str` payloads across pipes).

### Workaround

None from user Wilo code for stdout. For file I/O, RFC-9 (`docs/rfcs/rfc-9.md`, line 58) specifies short-write retry loops for `fs--write` and `fs--pwrite`.

### Fix direction

Extract a shared `$write_all (param $fd i32) (param $ptr i32) (param $len i32)` helper that:
1. Loops while `$len > 0`, calling `$fd_write` with `iov` at `0..7` and `nwritten` at `12..15` (safe against overlap with `$print_char` at `8..11`, `$print_i64` at `32..63`, and `$print_str` at `64..65535`).
2. Checks the returned `errno` and advances `$ptr`/`$len` by `nwritten`.
3. Exits or traps when `errno != 0` or `nwritten == 0` to prevent infinite loops.

Because `print-*` returns `unit`, align the failure behavior (return early vs. `unreachable` trap) with RFC-9's policy before implementing.

---

## #005: `str-slice` breaks UTF-8 invariant

- **Status:** `resolved` (`$str_slice` now traps on non-UTF-8-boundary `start`/`end` offsets; RFC-3 updated to match RFC-8)
- **Severity:** Low
- **Component:** `emit_wat/runtime`, `RFC-3` / `RFC-8` (`src/emit_wat/wat/string_helpers.wat`, lines 71–85)
- **Verified:** Reproduced via `wilo run` (`5255d75`)

### The pattern

`docs/rfcs/rfc-3.md` (line 99) defines `str-slice` as returning a new `str` for raw byte range `[start, end)`, trapping only when `start < 0`, `end < start`, or `end > len`. However, `docs/rfcs/rfc-8.md` treats `str` as strictly valid UTF-8 and enforces full validation in `bytes-to-str` (`$bytes_valid_utf8`).

Because string literals, `str-concat`, and `bytes-to-str` all preserve UTF-8, `str-slice` is the only operation that can construct an invalid-UTF-8 `str`.

### Reproduction

```clojure
(defn main []
  (let [bad (str-slice "안녕" 0 1)
        bs (bytes-from-str bad)]
    (if (bytes-valid-utf8? bs)
      (print-i64 1)
      (print-i64 0))))
```

Prints `0` (`false`).

### Workaround

Only pass UTF-8 character-boundary byte offsets to `str-slice`. For arbitrary byte-level slicing, convert with `bytes-from-str` and use `bytes-slice`.

### Fix direction

Because `$str` inputs are already valid UTF-8, `$str_slice` only needs an **O(1)** boundary check before copying: trap with `unreachable` if `start < len` and `(s[start] & 0xC0) == 0x80`, or if `end < len` and `(s[end] & 0xC0) == 0x80`. Update `docs/rfcs/rfc-3.md` alongside the change since this tightens the documented contract.
