# RFC-55: Varint, Fixed-Width Framing, and Order-Preserving Composite Key Encoding (`std/encoding.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-5 (`docs/rfcs/rfc-5.md`), RFC-8 (`docs/rfcs/rfc-8.md`), RFC-54 (`docs/rfcs/rfc-54.md`)
- **Target:** Pure-Wilo `std/encoding.wilo` (zero compiler changes)

---

## 1. Summary

Storage engines rely on two distinct binary encoding disciplines:

1. **Compact framing (LEB128 varints & fixed-width integers):** Used in SSTable entry headers (`shared_len`, `unshared_len`, `value_len`), Snappy uncompressed lengths (RFC-57), WAL payloads, and block footers where small integers should occupy 1–2 bytes.
2. **Order-preserving composite key encoding (`ordkey-*`):** Used for MVCC internal keys `(user_key ASC, seqno DESC, kind DESC)`, B+Tree secondary indexes `(table_id, col1, col2, primary_key)`, and range-partitioned keys where **bytewise unsigned lexicographic comparison (`bytes` `<` / `bytes-view-cmp`) MUST match semantic tuple comparison**.

RFC-55 specifies `std/encoding.wilo` as a pure-Wilo standard library module with **zero compiler changes**, built directly on RFC-5 bitwise operations, RFC-8 `bytes-builder`, and RFC-54 `BytesView` / `ByteCursor`.

### Goals
- Canonical unsigned LEB128 (`uvarint`) and ZigZag signed LEB128 (`svarint`) encoders and bounds-checked decoders with strict overflow and canonicality validation.
- Fixed-width `u16` (in `i32`), `i32`, `i64` (LE/BE) and length-prefixed framing helpers over `bytes-builder` and `ByteCursor`.
- Prefix-free, invertible, unsigned-byte **order-preserving composite key encoding** for:
  - Unsigned 32/64-bit integers (`ASC` and `DESC`),
  - Signed 32/64-bit integers (`ASC` and `DESC`),
  - Arbitrary byte strings and UTF-8 strings (`ASC` and `DESC`, supporting embedded `0x00` bytes),
  - Booleans (`ASC` and `DESC`).
- Tail-recursive encoding/decoding loops with zero intermediate allocations when encoding into a `bytes-builder` or decoding via `ByteCursor`.

### Non-Goals
- Self-describing schema formats (JSON, MessagePack, CBOR, Protobuf).
- Order-preserving IEEE-754 floating-point encoding (`f32`/`f64` NaN canonicalization and sign-magnitude flipping can be added in a future extension if SQL/analytics indexes require float keys).
- Compiler macros or automatic `defrecord` serialization derivation.

---

## 2. Motivation for Functional KV, LSM-Trees, and MVCC

Wilo's `(OrdMap bytes v)` (RFC-7 + RFC-8) and SSTable binary search (RFC-54 `bytes-view-cmp`) sort keys strictly by **unsigned byte lexicographic order**. Without a canonical order-preserving key codec:
- Signed negative `i64` values (`-1 = 0xFFFFFFFFFFFFFFFF`) sort *after* positive integers (`1 = 0x0000000000000001`).
- Concatenating variable-length fields (`"a" || "bc"` vs `"ab" || "c"`) collides and breaks prefix isolation.
- MVCC lookup for key `k` at snapshot `S` needs to seek to `(k, S)` and immediately see the newest version with `seqno <= S`, which requires `seqno` to sort in **descending** order while `user_key` sorts in **ascending** order.

`std/encoding.wilo` solves all three cleanly in pure Wilo so MemTables, WALs, SSTables, and secondary indexes share one well-tested wire format.

---

## 3. Data Representation & Wire Formats

### 3.1 Unsigned & Signed LEB128 Varints

- **`uvarint` (64-bit unsigned bit-pattern stored in `i64`):**
  - Emits 7 bits per byte LSB-first; sets bit 7 (`0x80`) on every byte except the final byte.
  - Encodes `0` in 1 byte (`0x00`); `127` in 1 byte (`0x7F`); `128` in 2 bytes (`0x80 0x01`); `u64::MAX` (`-1` in `i64`) in 10 bytes (`9 × 0xFF`, `0x01`).
  - **Strict decoding rules:**
    - Truncated input before a byte with bit 7 clear returns `(Err (UnexpectedEof 1 0))`.
    - A 10th byte with value `> 1` returns `(Err (Overflow "uvarint exceeds 64 bits"))`.
    - Non-canonical trailing zero bytes (a final `0x00` byte after the first byte) are rejected with `(Err (InvalidFormat "non-canonical varint"))` so every value has a unique wire representation.
- **`svarint` (ZigZag-encoded signed `i64`):**
  - Maps small-magnitude negative and positive integers to small unsigned values:
    - `enc(x) = (bit-xor (shl x 1) (shr-s x 63))` (`0 -> 0, -1 -> 1, 1 -> 2, -2 -> 3, i64::MIN -> u64::MAX`).
    - `dec(u) = (bit-xor (shr-u u 1) (- 0 (bit-and u 1)))`.
  - Encoded/decoded as `uvarint`, inheriting identical 1–10 byte bounds and canonicality checks.

### 3.2 Order-Preserving Composite Key Encoding (`ordkey-*`)

Every `ordkey-*` component is **prefix-free** (no valid encoding of one value is a prefix of another value's encoding of the same type) and **strictly order-preserving** under unsigned bytewise comparison. Therefore, concatenating any fixed schema of components `(c1, c2, ..., ck)` preserves exact lexicographic tuple order.

| Type & Direction | Wire Encoding | Exact Order Guarantee |
| :--- | :--- | :--- |
| `bool` ASC / DESC | `0x00` (`false`), `0x01` (`true`) / inverted `0xFF`, `0xFE` | `false < true` (ASC) |
| `u32` (in `i32`) ASC | 4-byte big-endian `x` | Unsigned 32-bit ascending |
| `u32` (in `i32`) DESC | 4-byte big-endian `(bit-not x)` | Unsigned 32-bit descending |
| `u64` (in `i64`) ASC | 8-byte big-endian `x` | Unsigned 64-bit ascending |
| `u64` (in `i64`) DESC | 8-byte big-endian `(bit-not x)` | Unsigned 64-bit descending |
| `i32` ASC | 4-byte big-endian `(bit-xor x -2147483648i32)` (`^ 0x80000000`) | `i32::MIN (0x00000000) < 0 (0x80000000) < i32::MAX (0xFFFFFFFF)` |
| `i32` DESC | 4-byte big-endian `(bit-not (bit-xor x -2147483648i32))` | `i32::MAX < 0 < i32::MIN` |
| `i64` ASC | 8-byte big-endian `(bit-xor x -9223372036854775808)` (`^ 0x8000000000000000`) | `i64::MIN < 0 < i64::MAX` |
| `i64` DESC | 8-byte big-endian `(bit-not (bit-xor x -9223372036854775808))` | `i64::MAX < 0 < i64::MIN` |
| `bytes` / `BytesView` ASC | Each non-zero byte `b` emitted verbatim; each `0x00` byte escaped as `0x00 0xFF`; terminated by `0x00 0x00` | Exact unsigned bytewise order, handles embedded `0x00`, prefix-free |
| `bytes` / `BytesView` DESC | Bitwise-NOT of every byte of the ASC encoding: non-zero `b -> (255 - b)`, `0x00 -> 0xFF 0x00`, terminated by `0xFF 0xFF` | Exact reverse unsigned bytewise order, prefix-free |

**Proof sketch for escaped byte strings (ASC):**
- Given two distinct byte strings `a` and `b`:
  1. If `a` is a proper prefix of `b`, at position `len(a)` the ASC encoding of `a` emits the terminator `0x00 0x00`. The encoding of `b` at the same position either emits a non-zero byte `b[len(a)] > 0x00` (so `0x00 < b[len(a)]`) or escapes `b[len(a)] == 0x00` as `0x00 0xFF` (so second byte `0x00 < 0xFF`). In both cases, `enc(a) < enc(b)`.
  2. If `a` and `b` first differ at index `i` with `a[i] < b[i]`, their encodings agree before `i` and differ on the first byte emitted for index `i` (`a[i] < b[i]`, even when `a[i] == 0x00`). Thus `enc(a) < enc(b)`.
- For **DESC**, bitwise-NOT (`255 - x`) is a strict order-reversing bijection on `[0x00, 0xFF]`; because ASC is prefix-free, two distinct ASC encodings always differ at some index within `min(len(enc(a)), len(enc(b)))`, where bitwise-NOT flips the inequality strictly.

**Decoder validation:**
- In ASC byte-string decoding, any `0x00` followed by a byte other than `0x00` or `0xFF` returns `(Err (InvalidFormat "invalid ordkey escape"))`; hitting EOF before `0x00 0x00` returns `(Err (UnexpectedEof 2 0))`.
- Symmetrically, DESC decoding requires `0xFF` to be followed by `0xFF` (terminator) or `0x00` (escaped `0x00`).

---

## 4. Public API & Type Signatures (`std/encoding.wilo`)

Dependencies: `std/option.wilo`, `std/result.wilo`, `std/bytes_view.wilo`. Internal helpers use `enc--*` / `ordkey--*`.

### 4.1 Varints & Framing

| Function | Type | Semantics |
| :--- | :--- | :--- |
| `enc-uvarint-len` | `(fn [i64] i64)` | Exact encoded byte length (`1..=10`) of unsigned 64-bit value |
| `enc-push-uvarint` | `(fn [bytes-builder i64] unit)` | Appends canonical unsigned LEB128 varint |
| `dec-uvarint` | `(fn [ByteCursor] (Result (tuple i64 ByteCursor) DecodeError))` | Decodes canonical unsigned LEB128 varint |
| `enc-zigzag` | `(fn [i64] i64)` | ZigZag encodes signed `i64` to unsigned bit-pattern |
| `dec-zigzag` | `(fn [i64] i64)` | Reverses ZigZag encoding back to signed `i64` |
| `enc-push-svarint` | `(fn [bytes-builder i64] unit)` | Appends ZigZag-encoded signed LEB128 varint |
| `dec-svarint` | `(fn [ByteCursor] (Result (tuple i64 ByteCursor) DecodeError))` | Decodes ZigZag signed LEB128 varint |
| `enc-push-u16-le` / `enc-push-u16-be` | `(fn [bytes-builder i32] unit)` | Appends low 16 bits in LE or BE order |
| `dec-u16-le` / `dec-u16-be` | `(fn [ByteCursor] (Result (tuple i32 ByteCursor) DecodeError))` | Decodes unsigned 16-bit integer (`0..=65535`) |
| `enc-push-len-prefixed` | `(fn [bytes-builder BytesView] unit)` | Appends `uvarint(len)` followed by raw view bytes |
| `dec-len-prefixed-view` | `(fn [ByteCursor] (Result (tuple BytesView ByteCursor) DecodeError))` | Reads `uvarint(len)` and returns zero-copy `BytesView` of payload |
| `dec-len-prefixed-bytes` | `(fn [ByteCursor] (Result (tuple bytes ByteCursor) DecodeError))` | Reads `uvarint(len)` and copies payload into owned `bytes` |

### 4.2 Order-Preserving Composite Keys (`ordkey-*`)

| Function | Type | Semantics |
| :--- | :--- | :--- |
| `ordkey-push-bool-asc` / `ordkey-push-bool-desc` | `(fn [bytes-builder bool] unit)` | Appends 1-byte order-preserving boolean |
| `ordkey-dec-bool-asc` / `ordkey-dec-bool-desc` | `(fn [ByteCursor] (Result (tuple bool ByteCursor) DecodeError))` | Decodes boolean (`InvalidFormat` on bytes outside `{0,1}` / `{254,255}`) |
| `ordkey-push-u32-asc` / `ordkey-push-u32-desc` | `(fn [bytes-builder i32] unit)` | Appends 4-byte unsigned-ordered `i32` |
| `ordkey-dec-u32-asc` / `ordkey-dec-u32-desc` | `(fn [ByteCursor] (Result (tuple i32 ByteCursor) DecodeError))` | Decodes 4-byte unsigned-ordered `i32` |
| `ordkey-push-u64-asc` / `ordkey-push-u64-desc` | `(fn [bytes-builder i64] unit)` | Appends 8-byte unsigned-ordered `i64` |
| `ordkey-dec-u64-asc` / `ordkey-dec-u64-desc` | `(fn [ByteCursor] (Result (tuple i64 ByteCursor) DecodeError))` | Decodes 8-byte unsigned-ordered `i64` |
| `ordkey-push-i32-asc` / `ordkey-push-i32-desc` | `(fn [bytes-builder i32] unit)` | Appends sign-bit-flipped 4-byte signed `i32` |
| `ordkey-dec-i32-asc` / `ordkey-dec-i32-desc` | `(fn [ByteCursor] (Result (tuple i32 ByteCursor) DecodeError))` | Decodes sign-bit-flipped `i32` |
| `ordkey-push-i64-asc` / `ordkey-push-i64-desc` | `(fn [bytes-builder i64] unit)` | Appends sign-bit-flipped 8-byte signed `i64` |
| `ordkey-dec-i64-asc` / `ordkey-dec-i64-desc` | `(fn [ByteCursor] (Result (tuple i64 ByteCursor) DecodeError))` | Decodes sign-bit-flipped `i64` |
| `ordkey-push-bytes-asc` / `ordkey-push-bytes-desc` | `(fn [bytes-builder BytesView] unit)` | Appends 0x00-escaped (or inverted) prefix-free byte string |
| `ordkey-dec-bytes-asc` / `ordkey-dec-bytes-desc` | `(fn [ByteCursor] (Result (tuple bytes ByteCursor) DecodeError))` | Decodes escaped byte string into owned `bytes` |
| `ordkey-push-str-asc` / `ordkey-push-str-desc` | `(fn [bytes-builder str] unit)` | Encodes UTF-8 bytes of `str` via `ordkey-push-bytes-*` |
| `ordkey-dec-str-asc` / `ordkey-dec-str-desc` | `(fn [ByteCursor] (Result (tuple str ByteCursor) DecodeError))` | Decodes bytes and validates UTF-8 (`InvalidFormat` if invalid UTF-8) |
| `ordkey-prefix-upper-bound` | `(fn [BytesView] (Option bytes))` | Computes smallest byte string strictly greater than every string with prefix `p` (increments rightmost `< 0xFF` byte); `(None)` if all `0xFF` |

---

## 5. Complexity & Pure-Functional Invariants

- **Time complexity:** `O(1)` for all fixed-width and varint operations (at most 10 iterations); `O(n)` single pass for byte-string escaping/unescaping and `ordkey-prefix-upper-bound`.
- **Space & allocation:** Encoding writes directly into a caller-supplied `bytes-builder` (which freezes to immutable `bytes` on exit). Decoding fixed-width types, varints, and `dec-len-prefixed-view` performs **zero** heap byte-array allocations.
- **Exact invertibility:** For every value `x` of type `T`, encoding into a fresh builder, freezing, and decoding via `ByteCursor` yields `(Ok (tuple x eof_cursor))`.
- **Tail recursion:** All byte-loop helpers (`enc--uvarint-loop`, `ordkey--push-escaped`, `ordkey--dec-escaped`) are strictly tail-recursive (`return_call`), handling arbitrarily long keys without Wasm stack growth.

---

## 6. Example Usage: MVCC Internal Key Encoding

```clojure
;; Run with: wilo run std/option.wilo std/result.wilo std/bytes_view.wilo std/encoding.wilo app.wilo

;; MVCC key: (user_key ASC, seqno DESC, kind DESC)
;; Newest snapshot version for a user key sorts FIRST under `bytes` `<`.
(defn encode-mvcc-key [^BytesView user-key ^i64 seqno ^i32 kind] -> bytes
  (let [b (bytes-builder-with-capacity (+ (bytes-view-len user-key) 12))]
    (ordkey-push-bytes-asc b user-key)
    (ordkey-push-u64-desc b seqno)
    (bytes-builder-push b (bit-xor (bit-and kind 255i32) 255i32))
    (bytes-builder-freeze b)))

(defn main []
  (let [k-alice (bytes-view-from-bytes (bytes-from-str "alice"))
        k-bob   (bytes-view-from-bytes (bytes-from-str "bob"))
        a-v10   (encode-mvcc-key k-alice 10 1i32)
        a-v2    (encode-mvcc-key k-alice 2 1i32)
        b-v100  (encode-mvcc-key k-bob 100 1i32)]
    ;; Same user key: newer seqno (10) sorts BEFORE older seqno (2)
    (assert (< a-v10 a-v2))
    ;; Different user keys: "alice" sorts BEFORE "bob" regardless of seqno
    (assert (< a-v2 b-v100))
    (println "RFC55_OK")))
```

---

## 7. Testing & Verification Plan

1. **Varint exhaustive boundary tests (`tests/storage_encoding.rs`):**
   - `uvarint`: `0`, `1`, `127`, `128`, `16383`, `16384`, `i32::MAX`, `i64::MAX`, `-1` (`u64::MAX`), verifying exact byte lengths (`1..=10`) and round-trips.
   - `svarint`: `0`, `-1`, `1`, `-2`, `63`, `-64`, `64`, `-65`, `i64::MIN`, `i64::MAX`.
   - Error cases: empty input (`UnexpectedEof`), truncated multi-byte varint, 10th byte `>= 2` (`Overflow`), 11-byte continuation stream (`Overflow`), and non-canonical overlong encodings like `[0x80, 0x00]` (`InvalidFormat`).
2. **Order-preservation property tests:**
   - All pairs `(x, y)` from boundary sets of `i32`, `i64`, `u32`, `u64` (including `MIN`, `-1`, `0`, `1`, `MAX`) verifying `(< x y) == (< (enc-asc x) (enc-asc y))` and `(> x y) == (< (enc-desc x) (enc-desc y))`.
   - Byte strings containing empty bytes, leading/middle/trailing `0x00` and `0xFF`, prefix chains (`""`, `"\0"`, `"\0\0"`, `"\0\1"`, `"\1"`), verifying both ASC and DESC strict ordering, prefix-freedom inside multi-component tuples, and round-trip decoding.
   - `ordkey-prefix-upper-bound`: normal strings, trailing `0xFF` carry propagation, empty string, and all-`0xFF` returning `(None)`.
3. **MVCC & `OrdMap` integration:** Insert encoded `(user_key ASC, seqno DESC)` keys into `(OrdMap bytes bytes)` and verify `ordmap-fold-range` retrieves versions in exact MVCC snapshot order.
