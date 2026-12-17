# RFC-8: `bytes` and Freeze-on-Exit `bytes-builder`

- **Status:** Implemented
- **Date:** 2026-12-18
- **Depends on:** RFC-3 (`docs/rfcs/rfc-3.md`), RFC-5 (`docs/rfcs/rfc-5.md`)
- **Target:** Two built-in monomorphic WasmGC primitive types (`bytes` and `bytes-builder`) with zero-copy `freeze` for in-place binary construction and `Eq`/`Ord` support on `bytes`

---

## 1. Summary

Wilo currently represents text as UTF-8 `str` and only provides 32/64-bit integer widths (`i32`, `i64`). Binary workloads—such as hashing, Bloom filters, wire protocols, serialization, and 4 KiB storage-engine pages—require compact byte storage and efficient incremental/random-access construction without copying an entire 4 KiB buffer on every byte write.

RFC-8 introduces two **monomorphic** built-in WasmGC types:

1. **`bytes`:** An immutable, packed byte sequence backed by `(type $bytes (array (mut i8)))`—nominally distinct from UTF-8 `str` (may contain arbitrary non-UTF-8 bytes), supporting unsigned byte indexing, little/big-endian fixed-width reads, slicing, concatenation, UTF-8 conversion, and built-in `Eq`/`Ord` (unsigned lexicographic comparison, enabling `(OrdMap bytes v)`).
2. **`bytes-builder`:** A single-use mutable byte buffer supporting amortized `O(1)` appends and `O(1)` random-access in-place writes, finalized into an immutable `bytes` value via **`bytes-builder-freeze`**. Once frozen, any further operation on the builder traps immediately at runtime.

### Why Monomorphic (Preserving HM Soundness & Simplicity)
Because both `bytes` and `bytes-builder` are **monomorphic** (storing only 8-bit bytes, with no type parameters), introducing `bytes-builder` does **not** require adding the Hindley-Milner *value restriction* to `let` generalization, nor does it require lifetimes or a borrow checker. Once frozen, the resulting `bytes` value is strictly immutable and freely shareable across snapshots, caches, closures, and collections.

### Goals (Milestone 8)
- Compact 1-byte-per-element storage on the WasmGC heap (`(array (mut i8))`)—no linear-memory heap allocation.
- Keep `bytes` and `str` strictly distinct at the type level (no implicit coercion).
- Provide `O(1)` zero-copy `bytes-builder-freeze` when `len == capacity` (e.g., fixed-size pages created with `bytes-builder-zeroed` or `bytes-builder-with-capacity`), and trim with a single `array.copy` when `len < capacity`.
- Provide little-endian and big-endian `i32`/`i64` reads and writes for binary framing and page serialization.
- Implement `Eq` and `Ord` for `bytes` (unsigned lexicographic order) so `bytes` works directly as keys in `OrdMap` (RFC-7).
- Emit zero extra WAT when a program does not use `bytes` or `bytes-builder` (`uses_bytes` / `uses_bytes_builder` flags).

### Non-Goals (Deferred to Future RFCs)
- General unsigned/narrow primitive integer types (`u8`, `u16`, `u32`, `u64`, `i8`, `i16`).
- Polymorphic mutable containers (`ref`, `(mut-array a)`, `transient`).
- Byte-string reader literals (e.g., `b"..."`).
- Base64/hex encoding helpers or compression (belong in `std/`).
- Decoupling from `std/option.wilo`: compiler built-ins do not reference `Option`; `bytes-to-str` traps on invalid UTF-8 and pairs with a `bytes-valid-utf8?` predicate (so `std/` can wrap it into `(Option str)` or `(Result str ...)`).

---

## 2. Type System & Representation

### 2.1 Primitive Types & Constraints
- Add `PrimType::Bytes` (`bytes`) and `PrimType::BytesBuilder` (`bytes-builder`) to `src/ast.rs`, `src/parser.rs`, `src/types.rs`, and `src/lower/`.
- In `src/types.rs`, `Constraint::Prims(u8)` currently occupies all 8 bits (`BIT_I32` through `BIT_STR`). Widen `Constraint::Prims` from `u8` to **`u16`** and add `BIT_BYTES = 1 << 8` and `BIT_BYTES_BUILDER = 1 << 9`.
  - `bytes` belongs to `MASK_EQ` and `MASK_ORD` (unsigned lexicographic comparison, matching `str` byte order).
  - `bytes-builder` belongs to `Constraint::Any` only (it does **not** implement `Eq` or `Ord`).
- `bytes` and `bytes-builder` are valid anywhere a primitive GC reference is valid (parameters, returns, closures, tuples, records, ADTs, arrays, `Vec`, `OrdMap`).

### 2.2 WasmGC Heap Representation
Emitted inside the module's unified `rec` group (in `src/emit_wat/types.rs`) only when used:

```wat
;; Packed immutable-to-Wilo byte array (distinct from $str)
(type $bytes (array (mut i8)))

;; Resizable builder finalized by `bytes-builder-freeze`
(type $bytes_builder
  (struct
    (field $buf (mut (ref null $bytes)))
    (field $len (mut i32))
    (field $frozen (mut i32))))
```

- All lengths and indices use `i64` in Wilo's surface API (matching `str` and `array`), validated against `0 <= n <= i32::MAX` (`2147483647`) before narrowing to Wasm `i32` (trapping with `unreachable` on out-of-range values).
- Byte values are exchanged as `i32`:
  - Reads zero-extend to `0..=255` via `array.get_u $bytes`.
  - Writes store the low 8 bits (`val & 0xFF`) via `array.set $bytes`, matching Wasm's `i8` storage semantics.
- Capacity growth on `bytes-builder-push*`: doubles current backing capacity (starting from `16` when `0`), clamped so it never overflows `i32::MAX`, and copies existing `0..len` bytes via `array.copy`.
- **Freeze semantics (`bytes-builder-freeze b`):**
  1. Trap if `b.$frozen != 0`.
  2. Set `b.$frozen = 1`.
  3. Read `arr = ref.as_non_null(b.$buf)` and `n = b.$len`, then clear `b.$buf = ref.null $bytes` (so the frozen builder does not retain the buffer if kept alive).
  4. If `n == (array.len arr)`, return `arr` directly (**zero copy**).
  5. Otherwise allocate a fresh `$bytes` of length `n`, copy `0..n` with `array.copy`, and return it.
- **Post-freeze safety:** Every `bytes-builder-*` operation checks `b.$frozen != 0` and traps with `unreachable` if true. (This relies on Wasm's single-threaded execution model; no atomic synchronization is needed.)

---

## 3. Built-in API

### 3.1 Immutable `bytes`

| Built-in | Type | Semantics |
| :--- | :--- | :--- |
| `bytes-empty` | `(fn [] bytes)` | Returns an empty 0-byte `bytes` |
| `bytes-len` | `(fn [bytes] i64)` | Returns byte length |
| `bytes-get` | `(fn [bytes i64] i32)` | Returns unsigned byte (`0..=255`) at `i`; traps if out of bounds |
| `bytes-get-i32-le` | `(fn [bytes i64] i32)` | Reads 4-byte little-endian `i32` starting at `i`; traps if `i < 0` or `i + 4 > len` |
| `bytes-get-i32-be` | `(fn [bytes i64] i32)` | Reads 4-byte big-endian `i32` starting at `i`; traps if `i < 0` or `i + 4 > len` |
| `bytes-get-i64-le` | `(fn [bytes i64] i64)` | Reads 8-byte little-endian `i64` starting at `i`; traps if `i < 0` or `i + 8 > len` |
| `bytes-get-i64-be` | `(fn [bytes i64] i64)` | Reads 8-byte big-endian `i64` starting at `i`; traps if `i < 0` or `i + 8 > len` |
| `bytes-slice` | `(fn [bytes i64 i64] bytes)` | Copies half-open range `[start, end)`; traps if invalid or out of bounds |
| `bytes-concat` | `(fn [bytes bytes] bytes)` | Concatenates two `bytes` values; traps on length overflow |
| `bytes-from-str` | `(fn [str] bytes)` | Copies UTF-8 bytes of `s` into a fresh `bytes` |
| `bytes-valid-utf8?` | `(fn [bytes] bool)` | Returns `true` iff `b` is strictly valid UTF-8 (rejects overlongs, surrogates `U+D800..U+DFFF`, and `> U+10FFFF`) |
| `bytes-to-str` | `(fn [bytes] str)` | Validates UTF-8 and copies into a `str`; traps with `unreachable` if invalid |

*Comparisons:* `=`, `!=`, `<`, `<=`, `>`, `>=` operate on `bytes` using unsigned lexicographic ordering (reusing the same `$bytes_eq` / `$bytes_cmp` algorithm as `$str_eq` / `$str_cmp`).

### 3.2 Mutable `bytes-builder`

| Built-in | Type | Semantics |
| :--- | :--- | :--- |
| `bytes-builder-new` | `(fn [] bytes-builder)` | Creates an empty builder with capacity `0` |
| `bytes-builder-with-capacity` | `(fn [i64] bytes-builder)` | Creates an empty builder preallocated for `cap` bytes; traps if invalid |
| `bytes-builder-zeroed` | `(fn [i64] bytes-builder)` | Creates a builder of length `n` and capacity `n` filled with `0` (ideal for fixed pages and Bloom filters) |
| `bytes-builder-len` | `(fn [bytes-builder] i64)` | Returns current length; traps if frozen |
| `bytes-builder-get` | `(fn [bytes-builder i64] i32)` | Reads unsigned byte at `i`; traps if frozen or out of bounds |
| `bytes-builder-set` | `(fn [bytes-builder i64 i32] unit)` | Writes low 8 bits of `v` at `i`; traps if frozen or out of bounds |
| `bytes-builder-set-i32-le` | `(fn [bytes-builder i64 i32] unit)` | Writes 4-byte little-endian `i32` at `i`; traps if frozen or out of bounds |
| `bytes-builder-set-i32-be` | `(fn [bytes-builder i64 i32] unit)` | Writes 4-byte big-endian `i32` at `i`; traps if frozen or out of bounds |
| `bytes-builder-set-i64-le` | `(fn [bytes-builder i64 i64] unit)` | Writes 8-byte little-endian `i64` at `i`; traps if frozen or out of bounds |
| `bytes-builder-set-i64-be` | `(fn [bytes-builder i64 i64] unit)` | Writes 8-byte big-endian `i64` at `i`; traps if frozen or out of bounds |
| `bytes-builder-push` | `(fn [bytes-builder i32] unit)` | Appends low 8 bits of `v`, growing if needed; traps if frozen |
| `bytes-builder-push-bytes` | `(fn [bytes-builder bytes] unit)` | Appends all bytes of `src` via `array.copy`; traps if frozen |
| `bytes-builder-push-i32-le` | `(fn [bytes-builder i32] unit)` | Appends 4-byte little-endian `i32`; traps if frozen |
| `bytes-builder-push-i32-be` | `(fn [bytes-builder i32] unit)` | Appends 4-byte big-endian `i32`; traps if frozen |
| `bytes-builder-push-i64-le` | `(fn [bytes-builder i64] unit)` | Appends 8-byte little-endian `i64`; traps if frozen |
| `bytes-builder-push-i64-be` | `(fn [bytes-builder i64] unit)` | Appends 8-byte big-endian `i64`; traps if frozen |
| `bytes-builder-freeze` | `(fn [bytes-builder] bytes)` | Marks frozen and returns immutable `bytes` (zero-copy when `len == cap`); traps if already frozen |

*Bounds check note:* All range checks for multi-byte ops (e.g., `i + 8 > len`) must avoid `i64` addition overflow by writing `i < 0 || i > len - width` (or after checking `i <= i32::MAX`).

---

## 4. End-to-End Example

```clojure
(defn main []
  ;; Build a 4096-byte page in place, then freeze with zero copy
  (let [b (bytes-builder-zeroed 4096)]
    (bytes-builder-set-i32-be b 0 1464421455i32) ;; magic "WILO"
    (bytes-builder-set-i64-le b 8 123456789012345)
    (let [page (bytes-builder-freeze b)]
      (assert (= (bytes-len page) 4096))
      (assert (= (bytes-get-i32-be page 0) 1464421455i32))
      (assert (= (bytes-get-i64-le page 8) 123456789012345))
      (assert (< (bytes-from-str "abc") (bytes-from-str "abd")))
      (println "RFC8_OK"))))
```

---

## 5. Verification Strategy

1. **Compiler & type tests (`tests/diagnostics.rs`):**
   - Rejects `=` / `<` on `bytes-builder`, rejects mixing `bytes` and `str` without conversion, and rejects redefining any new `bytes*` built-in.
   - Verifies existing programs not referencing `bytes` emit no `$bytes` or `$bytes_builder` WAT types.
2. **Runtime tests (`tests/sequences.rs`):**
   - All `bytes` and `bytes-builder` built-ins: empty, growth across reallocations, `zeroed` random access, endianness round-trips (`i32`/`i64` LE/BE including negative values and `MIN`/`MAX`), unsigned lexicographic comparisons (`0x7F < 0x80`).
   - Zero-copy freeze (`len == cap`) vs trimmed freeze (`len < cap`).
   - `bytes-from-str` / `bytes-valid-utf8?` / `bytes-to-str` round-trips (ASCII + 2/3/4-byte UTF-8) and rejection/trapping on invalid sequences (overlong, surrogate, truncated, `0xFF`).
   - Traps in `wasmtime` on out-of-bounds indices (including `i = i64::MAX` overflow attempts), negative capacities/lengths, and **every** post-freeze access including double-freeze.
   - First-class wrapper usage and storing `bytes` inside `(OrdMap bytes i64)` / `(Vec bytes)`.
3. **Benchmark:** `bench/micro_tests/bytes_page.wilo` benchmarking 4 KiB page serialization and Bloom-filter bit setting, passing `python3 bench/bench.py --smoke`.
