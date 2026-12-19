# RFC-54: Zero-Copy Byte Views (`BytesView`), Cursor Decoding, and Range Comparison (`std/bytes_view.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-2 (`docs/rfcs/rfc-2.md`), RFC-6 (`docs/rfcs/rfc-6.md`), RFC-7 (`docs/rfcs/rfc-7.md`), RFC-8 (`docs/rfcs/rfc-8.md`)
- **Target:** Minimal `bytes` range-operation compiler intrinsics (`bytes-eq-range`, `bytes-cmp-range`, `bytes-common-prefix`, `bytes-builder-push-range`) plus pure-Wilo `std/bytes_view.wilo`

---

## 1. Summary

RFC-8 introduced immutable `bytes` and freeze-on-exit `bytes-builder`, where `bytes-slice` allocates and copies a new WasmGC `(array (mut i8))`. While copying is safe and simple for small payloads, storage engines—such as SSTable 4 KiB–64 KiB data blocks, WAL record frames, and prefix-compressed index pages—constantly slice, compare, and sequentially parse thousands of keys and values inside a single immutable page buffer. Allocating a fresh `bytes` copy for every binary-search probe or decoded field would dominate GC pressure.

RFC-54 introduces:

1. **Four minimal compiler intrinsics** operating directly on `[off, off + len)` subranges of immutable `bytes` without allocation: `bytes-eq-range`, `bytes-cmp-range`, `bytes-common-prefix`, and `bytes-builder-push-range`.
2. **Pure-Wilo `std/bytes_view.wilo`** providing:
   - **`BytesView`:** An immutable, zero-copy slice `(defrecord BytesView [^bytes buf ^i64 off ^i64 len])` supporting O(1) sub-slicing, fixed-width endian reads, unsigned lexicographic comparison, prefix/suffix tests, and materialization back to owned `bytes`.
   - **`ByteCursor` & `DecodeError`:** A purely functional, bounds-checked sequential decoder returning `(Result (tuple a ByteCursor) DecodeError)` with zero mutable state and zero traps on malformed input.

### Goals
- Zero-allocation slicing, equality, three-way ordering, and longest-common-prefix calculation over subranges of `bytes`.
- Zero-copy append from a `BytesView` into a `bytes-builder` via WasmGC `array.copy`.
- Purely functional, recoverable binary decoding (`ByteCursor` + `DecodeError`) shared as the foundation for RFC-55 (varints & composite keys), RFC-56 (checksums), and RFC-57 (LZ4/Snappy compression).
- Zero extra WAT emitted for programs that do not use the new intrinsics (`uses_bytes_range_ops` / `uses_bytes` flags) and full dead-definition pruning for `std/bytes_view.wilo`.

### Non-Goals
- Mutable byte views or interior slices of an unfrozen `bytes-builder`.
- Implementing `Eq`/`Ord`/`Hash` constraints directly on `BytesView` (Wilo does not yet have user-defined typeclasses; callers use `bytes-view-eq?` / `bytes-view-cmp` or materialize owned `bytes` via `bytes-view-to-bytes` when inserting into `(OrdMap bytes v)`).
- Automatic lifetime splitting or GC compaction of parent buffers (callers holding a tiny view of a large 64 KiB page should call `bytes-view-to-bytes` before storing it long-term).

---

## 2. Motivation for Functional KV, LSM-Trees, and MemTables

In an LSM-tree or B+Tree storage engine built in purely immutable Wilo:
- **SSTable block lookup:** Binary search over restart points in a 4 KiB immutable `bytes` block compares a search key against dozens of in-block keys. Using `BytesView` + `bytes-cmp-range` performs every comparison in place with **zero heap allocations**.
- **Prefix compression:** SSTable block builders compute the shared byte prefix between adjacent keys (`bytes-view-common-prefix`) and emit only `(shared_len, unshared_len, unshared_suffix)` directly into a `bytes-builder` via `bytes-builder-push-range`.
- **WAL & page decoding:** Parsing headers, frames, and trailers through immutable `ByteCursor` transitions guarantees that truncated or corrupted files return structured `(Err (UnexpectedEof ...))` values rather than trapping the Wasm instance.

---

## 3. Data Representation & WasmGC Layout

### 3.1 Compiler Intrinsics (`src/typecheck/builtin.rs`, `src/emit_wat/`)

Four monomorphic built-ins operate directly on `$bytes` (`(array (mut i8))`) without allocating intermediate slices:

| Built-in | Type | Semantics |
| :--- | :--- | :--- |
| `bytes-eq-range` | `(fn [bytes i64 i64 bytes i64 i64] bool)` | Returns `true` iff `a[a_off .. a_off + a_len]` equals `b[b_off .. b_off + b_len]` byte-for-byte. |
| `bytes-cmp-range` | `(fn [bytes i64 i64 bytes i64 i64] i32)` | Unsigned lexicographic comparison of two ranges; returns `-1i32` (`<`), `0i32` (`=`), or `1i32` (`>`). |
| `bytes-common-prefix` | `(fn [bytes i64 i64 bytes i64 i64] i64)` | Returns the length `k` (`0 <= k <= min(a_len, b_len)`) of the longest matching byte prefix. |
| `bytes-builder-push-range` | `(fn [bytes-builder bytes i64 i64] unit)` | Appends `src[off .. off + len]` into `builder` via WasmGC `array.copy`; traps if frozen. |

**Bounds & overflow invariants:**
- Every intrinsic validates `off >= 0`, `len >= 0`, and `off <= (bytes-len buf) - len` using overflow-safe subtraction before narrowing indices to Wasm `i32`. Out-of-bounds ranges trap via `unreachable`.
- `$bytes_eq_range` short-circuits immediately on `a_len != b_len` and returns `true` when `ref.eq a b && a_off == b_off` (O(1) pointer-identity fast path).
- `$bytes_cmp_range` and `$bytes_common_prefix` read unsigned bytes via `array.get_u $bytes` in a tight loop with zero GC allocations.
- All four helpers are emitted lazily only when referenced (`uses_bytes_eq_range`, `uses_bytes_cmp_range`, `uses_bytes_common_prefix`, `uses_bytes_builder_push_range`), keeping untouched programs' WAT identical.

### 3.2 Pure-Wilo Types (`std/bytes_view.wilo`)

```clojure
;; Immutable zero-copy window into a `bytes` buffer.
;; Invariant: 0 <= off, 0 <= len, off + len <= (bytes-len buf).
(defrecord BytesView
  [^bytes buf
   ^i64 off
   ^i64 len])

;; Purely functional forward cursor over a `bytes` subrange [pos, end).
;; Invariant: 0 <= pos <= end <= (bytes-len buf).
(defrecord ByteCursor
  [^bytes buf
   ^i64 pos
   ^i64 end])

;; Recoverable binary decoding errors shared across std/bytes_view, std/encoding, and codecs.
(deftype DecodeError
  (UnexpectedEof i64 i64)   ;; needed-bytes, available-bytes
  (InvalidFormat str)       ;; malformed header, tag, or escape sequence
  (Overflow str)            ;; varint or length field exceeds representable bounds
  (TrailingBytes i64))      ;; remaining unread bytes when EOF was required
```

**WasmGC layout:**
- `BytesView` lowers to a single unboxed WasmGC struct `(struct (field $buf (ref $bytes)) (field $off i64) (field $len i64))` — 24 bytes of payload referencing the shared `$bytes`.
- `ByteCursor` flattens `buf`, `pos`, and `end` into a single 3-field struct (avoiding an extra pointer hop through `BytesView` on every byte read).
- All public functions in `std/bytes_view.wilo` destructure `BytesView` and `ByteCursor` via `match` rather than unqualified `(get v field)` so user records with `buf`, `off`, `len`, `pos`, or `end` fields never collide. Internal helpers use the `bytes-view--*` and `cursor--*` prefixes.

---

## 4. Public API & Type Signatures (`std/bytes_view.wilo`)

Dependencies: `std/option.wilo`, `std/result.wilo`.

### 4.1 `BytesView` Operations

| Function | Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `bytes-view-empty` | `(fn [] BytesView)` | `O(1)` | Returns an empty 0-byte view |
| `bytes-view-from-bytes` | `(fn [bytes] BytesView)` | `O(1)` | Wraps an entire `bytes` value with `off = 0, len = (bytes-len b)` |
| `bytes-view-slice` | `(fn [bytes i64 i64] (Option BytesView))` | `O(1)` | Bounds-checked view over `[off, off + len)`; `(None)` if out of bounds |
| `bytes-view-subslice` | `(fn [BytesView i64 i64] (Option BytesView))` | `O(1)` | Zero-copy subview at relative `[rel_off, rel_off + rel_len)` |
| `bytes-view-len` | `(fn [BytesView] i64)` | `O(1)` | Returns view length in bytes |
| `bytes-view-empty?` | `(fn [BytesView] bool)` | `O(1)` | Returns `true` iff `len == 0` |
| `bytes-view-get` | `(fn [BytesView i64] i32)` | `O(1)` | Unsigned byte (`0..=255`) at relative index `i`; traps if out of bounds |
| `bytes-view-get-opt` | `(fn [BytesView i64] (Option i32))` | `O(1)` | Bounds-checked unsigned byte read |
| `bytes-view-get-i32-le` | `(fn [BytesView i64] i32)` | `O(1)` | Little-endian `i32` at relative offset `i`; traps if out of bounds |
| `bytes-view-get-i32-be` | `(fn [BytesView i64] i32)` | `O(1)` | Big-endian `i32` at relative offset `i`; traps if out of bounds |
| `bytes-view-get-i64-le` | `(fn [BytesView i64] i64)` | `O(1)` | Little-endian `i64` at relative offset `i`; traps if out of bounds |
| `bytes-view-get-i64-be` | `(fn [BytesView i64] i64)` | `O(1)` | Big-endian `i64` at relative offset `i`; traps if out of bounds |
| `bytes-view-eq?` | `(fn [BytesView BytesView] bool)` | `O(min n)` | Zero-copy equality via `bytes-eq-range` |
| `bytes-view-cmp` | `(fn [BytesView BytesView] i32)` | `O(min n)` | Zero-copy unsigned lexicographic compare (`-1i32`, `0i32`, `1i32`) |
| `bytes-view-lt?` | `(fn [BytesView BytesView] bool)` | `O(min n)` | `(< (bytes-view-cmp a b) 0i32)` |
| `bytes-view-le?` | `(fn [BytesView BytesView] bool)` | `O(min n)` | `(<= (bytes-view-cmp a b) 0i32)` |
| `bytes-view-common-prefix` | `(fn [BytesView BytesView] i64)` | `O(min n)` | Longest shared prefix length via `bytes-common-prefix` |
| `bytes-view-starts-with?` | `(fn [BytesView BytesView] bool)` | `O(prefix)` | `true` iff `view` starts with `prefix` |
| `bytes-view-ends-with?` | `(fn [BytesView BytesView] bool)` | `O(suffix)` | `true` iff `view` ends with `suffix` |
| `bytes-view-to-bytes` | `(fn [BytesView] bytes)` | `O(len)` | Materializes a compact owned `bytes` (zero-copy if `off == 0 && len == (bytes-len buf)`) |
| `bytes-view-push-to` | `(fn [bytes-builder BytesView] unit)` | `O(len)` | Appends view bytes to `builder` via `bytes-builder-push-range` |

### 4.2 `ByteCursor` Operations

| Function | Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `cursor-from-view` | `(fn [BytesView] ByteCursor)` | `O(1)` | Creates a cursor positioned at the start of `view` |
| `cursor-from-bytes` | `(fn [bytes] ByteCursor)` | `O(1)` | Creates a cursor over the full `bytes` buffer |
| `cursor-remaining` | `(fn [ByteCursor] i64)` | `O(1)` | Remaining unread bytes (`end - pos`) |
| `cursor-eof?` | `(fn [ByteCursor] bool)` | `O(1)` | `true` iff `pos == end` |
| `cursor-rest-view` | `(fn [ByteCursor] BytesView)` | `O(1)` | Zero-copy `BytesView` of all remaining unread bytes |
| `cursor-skip` | `(fn [ByteCursor i64] (Result ByteCursor DecodeError))` | `O(1)` | Advances cursor by `n` bytes (`n >= 0`) or returns `UnexpectedEof` / `InvalidFormat` |
| `cursor-read-u8` | `(fn [ByteCursor] (Result (tuple i32 ByteCursor) DecodeError))` | `O(1)` | Reads 1 unsigned byte (`0..=255`) |
| `cursor-read-i32-le` | `(fn [ByteCursor] (Result (tuple i32 ByteCursor) DecodeError))` | `O(1)` | Reads 4-byte little-endian `i32` |
| `cursor-read-i32-be` | `(fn [ByteCursor] (Result (tuple i32 ByteCursor) DecodeError))` | `O(1)` | Reads 4-byte big-endian `i32` |
| `cursor-read-i64-le` | `(fn [ByteCursor] (Result (tuple i64 ByteCursor) DecodeError))` | `O(1)` | Reads 8-byte little-endian `i64` |
| `cursor-read-i64-be` | `(fn [ByteCursor] (Result (tuple i64 ByteCursor) DecodeError))` | `O(1)` | Reads 8-byte big-endian `i64` |
| `cursor-read-view` | `(fn [ByteCursor i64] (Result (tuple BytesView ByteCursor) DecodeError))` | `O(1)` | Reads an `n`-byte zero-copy `BytesView` |
| `cursor-read-bytes` | `(fn [ByteCursor i64] (Result (tuple bytes ByteCursor) DecodeError))` | `O(n)` | Reads and copies `n` bytes into owned `bytes` |
| `cursor-ensure-eof` | `(fn [ByteCursor] (Result unit DecodeError))` | `O(1)` | `(Ok nil)` if at EOF, else `(Err (TrailingBytes rem))` |

---

## 5. Complexity & Pure-Functional Invariants

1. **Referential transparency:** Because `bytes` is strictly immutable (RFC-8), every `BytesView` and `ByteCursor` is a pure value that can be shared freely across snapshots, retries, and speculative parsers (backtracking is simply reusing an earlier `ByteCursor` binding).
2. **Zero-copy fast paths:** `bytes-view-subslice`, `bytes-view-eq?`, `bytes-view-cmp`, `bytes-view-common-prefix`, and `cursor-read-view` allocate zero byte arrays. `bytes-view-to-bytes` returns `buf` directly without copying when the view spans the full underlying `bytes`.
3. **Overflow-safe arithmetic:** All sub-slicing and cursor advancement checks compute `(<= n (- end pos))` rather than `(<= (+ pos n) end)`, preventing signed `i64` wraparound on adversarial length headers (e.g., `n = i64::MAX`).
4. **GC retention guideline:** Callers extracting long-lived keys from a transient 4 KiB SSTable block should call `bytes-view-to-bytes` so the parent block can be collected by WasmGC.

---

## 6. Example Usage

```clojure
;; Run with: wilo run std/option.wilo std/result.wilo std/bytes_view.wilo app.wilo

(defn parse-record [^BytesView frame] -> (Result (tuple i64 BytesView) DecodeError)
  (let [c0 (cursor-from-view frame)]
    (result-and-then
      (fn [r1]
        (match r1
          [(tuple seqno c1)
           (result-and-then
             (fn [r2]
               (match r2
                 [(tuple klen c2)
                  (result-and-then
                    (fn [r3]
                      (match r3
                        [(tuple key-view c3)
                         (result-map (fn [_] (tuple seqno key-view))
                                     (cursor-ensure-eof c3))]))
                    (cursor-read-view c2 (i32->i64-u klen)))]))
             (cursor-read-i32-le c1))]))
      (cursor-read-i64-le c0))))

(defn main []
  (let [b (bytes-builder-new)
        _ (bytes-builder-push-i64-le b 42)
        _ (bytes-builder-push-i32-le b 5i32)
        _ (bytes-builder-push-bytes b (bytes-from-str "hello"))
        raw (bytes-builder-freeze b)
        v (bytes-view-from-bytes raw)]
    (match (parse-record v)
      [(Ok (tuple seqno kv))
       (do
         (assert (= seqno 42))
         (assert (bytes-view-eq? kv (bytes-view-from-bytes (bytes-from-str "hello"))))
         (assert (= (bytes-view-common-prefix kv (bytes-view-from-bytes (bytes-from-str "help!"))) 3))
         (println "RFC54_OK"))]
      [(Err _) (assert false)])))
```

---

## 7. Testing & Verification Plan

1. **Compiler & WAT tests (`tests/sequences.rs`, `tests/diagnostics.rs`):**
   - Verify programs not referencing `bytes-*-range` or `bytes-common-prefix` emit zero extra WAT helpers.
   - Test `bytes-eq-range`, `bytes-cmp-range`, `bytes-common-prefix`, and `bytes-builder-push-range` across empty slices, overlapping same-buffer slices, unsigned boundary bytes (`0x7F` vs `0x80`), prefix relationships, and out-of-bounds/overflow traps (`off = i64::MAX`, negative `len`, frozen builder).
2. **`std/bytes_view.wilo` runtime tests (`tests/storage_bytes_view.rs`):**
   - Nested `bytes-view-subslice` chains verifying exact relative offsets and bounds rejection (`(None)`).
   - `bytes-view-to-bytes` full-buffer zero-copy identity vs subview compaction.
   - `ByteCursor` round-trips for `u8`, `i32`/`i64` LE/BE, `cursor-read-view`, `cursor-skip`, `cursor-ensure-eof`.
   - Adversarial error handling: truncated buffers (`UnexpectedEof`), negative skip/read lengths (`InvalidFormat`), `i64::MAX` length overflow, trailing garbage (`TrailingBytes`), and speculative backtracking by reusing an earlier immutable `ByteCursor`.
   - User-defined record sharing field names `buf`, `off`, `len`, `pos`, `end` compiling cleanly alongside `std/bytes_view.wilo`.
