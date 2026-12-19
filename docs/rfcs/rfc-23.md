# RFC-23: SMT Encoding of Immutable Arrays (`(array T)`), `str`, and `bytes`

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-3 (`docs/rfcs/rfc-3.md`), RFC-8 (`docs/rfcs/rfc-8.md`), RFC-11 (`docs/rfcs/rfc-11.md`), RFC-20 (`docs/rfcs/rfc-20.md`), RFC-21 (`docs/rfcs/rfc-21.md`)
- **Target:** Length-indexed SMT array/sequence encodings (`src/verify/smt/sequences.rs`) for `(array T)` (including `ArrayTarget::Unit`), `bytes`, and UTF-8 `str`

---

## 1. Summary

Wilo's three built-in immutable sequence types—polymorphic `(array T)` (RFC-3, extended with `array-insert`/`array-remove` in RFC-11), immutable `bytes` (RFC-8), and UTF-8 `str` (RFC-3)—are the backbone of `std/vec.wilo`, `std/hashmap.wilo`, parsers, and binary page codecs. Because all three are **purely immutable** in Wilo, they have clean, alias-free mathematical semantics that map directly to SMT array theory (`Array Int T`) without heap framing or separation logic.

RFC-23 specifies `src/verify/smt/sequences.rs`:
1. **`(array T)`:** Length-indexed SMT datatype `(len: Int, data: (Array Int T))` with `0 <= len <= 2147483647` (matching WasmGC `i32` array lengths), exact axioms for all 11 array built-ins, and a length-only representation for `(array unit)` matching `ArrayTarget::Unit`.
2. **`bytes`:** Length-indexed byte array `(len: Int, data: (Array Int Int))` with element bounds `0 <= data[i] <= 255`, exact little/big-endian `i32`/`i64` read axioms, unsigned lexicographic `=`/`<`, and `bytes-valid-utf8?`.
3. **`str`:** UTF-8-valid byte sequence sharing the length-indexed byte model with UTF-8 validity invariant, `str-len`, `str-byte-at`, `str-concat`, `str-slice`, and `str-valid-boundary?` (for RFC-18 `Utf8Boundary` safety obligations).

### Goals
- Model `(array T)` operations (`array`, `array-len`, `array-make`, `array-get`, `array-set`, `array-push`, `array-slice`, `array-concat`, `array-insert`, `array-remove`, `array-init`) accurately enough to verify `std/vec.wilo` and `std/hashmap.wilo` bounds and functional correctness.
- Avoid SMT solver instability from `Seq` theory (which has uneven performance and limited support across Z3/cvc5 versions) by using standard `Array Int T` + length records with carefully triggered quantifiers.
- Handle zero-sized `(array unit)` cleanly via a length-only datatype matching `ArrayTarget::Unit` in `src/lower/mod.rs`.
- Model `bytes` endian reads and `bytes-from-str`/`bytes-to-str` round-trips faithfully.

### Non-Goals
- Mutable `bytes-builder` typestate verification (covered by effect/typestate rules or future RFC; `bytes-builder` is rejected in `^pure` functions per RFC-15).
- Full Unicode normalization or regex decision procedures over `str`.

---

## 2. Immutable Arrays: `(array T)`

### 2.1 Representation

For each element sort `S_T` (when `T != unit`):

```smt2
(declare-datatypes ((WiloArr_T 0))
  (((wilo_mk_arr_T
      (wilo_arr_len_T Int)
      (wilo_arr_data_T (Array Int S_T))))))

(define-fun wilo_wf_arr_T ((a WiloArr_T)) Bool
  (and (<= 0 (wilo_arr_len_T a))
       (<= (wilo_arr_len_T a) 2147483647)))
```

For `(array unit)` (`ArrayTarget::Unit` in `src/lower/mod.rs`), elements carry no information, so `sequences.rs` emits a minimal length-only datatype (zero `Array` theory overhead):

```smt2
(declare-datatypes ((WiloArr_Unit 0))
  (((wilo_mk_arr_Unit (wilo_arr_len_Unit Int)))))
```

### 2.2 Built-in Axioms

To prevent quantifier blowup, `array-get`, `array-len`, `array-set`, `array-push`, and literal `(array e0 ... ek)` compile directly into **quantifier-free** SMT terms:

| Wilo Operation | SMT Term / Specification |
| :--- | :--- |
| `(array-len a)` | `(wilo_arr_len a)` |
| `(array-get a i)` | `(select (wilo_arr_data a) i)` (guarded by `VcKind::ArrayBounds`: `0 <= i < len`) |
| `(array-set a i v)` | `(wilo_mk_arr (wilo_arr_len a) (store (wilo_arr_data a) i v))` |
| `(array-push a v)` | `(wilo_mk_arr (+ (wilo_arr_len a) 1) (store (wilo_arr_data a) (wilo_arr_len a) v))` |
| `(array e0 ... e_{k-1})` | `(wilo_mk_arr k (store ... (store default_arr 0 e0) ... (- k 1) e_{k-1}))` |
| `(array-make n v)` | `(wilo_mk_arr n ((as const (Array Int S_T)) v))` *(quantifier-free via SMT constant array!)* |

Bulk structural operations (`array-slice`, `array-concat`, `array-insert`, `array-remove`, `array-init`) are declared as uninterpreted functions with triggered defining axioms emitted **lazily** (only when the operation appears in the VC):

- **`array-slice(a, s, e)`** (with `0 <= s <= e <= len(a)`):
  ```smt2
  (assert (forall ((a WiloArr_T) (s Int) (e Int))
    (! (=> (and (<= 0 s) (<= s e) (<= e (wilo_arr_len a)))
           (= (wilo_arr_len (wilo_arr_slice a s e)) (- e s)))
       :pattern ((wilo_arr_slice a s e)))))
  (assert (forall ((a WiloArr_T) (s Int) (e Int) (i Int))
    (! (=> (and (<= 0 s) (<= s e) (<= e (wilo_arr_len a)) (<= 0 i) (< i (- e s)))
           (= (select (wilo_arr_data (wilo_arr_slice a s e)) i)
              (select (wilo_arr_data a) (+ s i))))
       :pattern ((select (wilo_arr_data (wilo_arr_slice a s e)) i)))))
  ```
- **`array-concat(a, b)`:** `len = len(a) + len(b)`; for `0 <= i < len(a)`, `res[i] = a[i]`; for `len(a) <= i < len(a) + len(b)`, `res[i] = b[i - len(a)]`.
- **`array-insert(a, idx, v)`** (RFC-11): `len = len(a) + 1`; `res[i] = a[i]` for `i < idx`, `res[idx] = v`, and `res[i] = a[i - 1]` for `idx < i <= len(a)`.
- **`array-remove(a, idx)`** (RFC-11): `len = len(a) - 1`; `res[i] = a[i]` for `i < idx`, and `res[i] = a[i + 1]` for `idx <= i < len(a) - 1`.
- **`array-init(n, f)`:** `len = n`, and for `0 <= i < n`, `res[i] = f(i)` (when `f` is `^pure`).

### 2.3 Extensionality

Because `wilo_arr_data` may hold arbitrary junk values at indices outside `[0, len)`, Wilo array equality (in specs) is modeled via `wilo_arr_eq` (`len(a) == len(b) && forall 0 <= i < len(a). a[i] == b[i]`) rather than raw SMT `=` on the underlying `Array Int S_T`.

---

## 3. Immutable `bytes` (RFC-8)

`bytes` uses the same length-indexed pattern with a byte-range invariant:

```smt2
(declare-datatypes ((WiloBytes 0))
  (((wilo_mk_bytes
      (wilo_bytes_len Int)
      (wilo_bytes_data (Array Int Int))))))

(define-fun wilo_wf_bytes ((b WiloBytes)) Bool
  (and (<= 0 (wilo_bytes_len b))
       (<= (wilo_bytes_len b) 2147483647)
       (forall ((i Int))
         (! (=> (and (<= 0 i) (< i (wilo_bytes_len b)))
                (and (<= 0 (select (wilo_bytes_data b) i))
                     (<= (select (wilo_bytes_data b) i) 255)))
            :pattern ((select (wilo_bytes_data b) i))))))
```

### 3.1 Endian Reads & Unsigned Lexicographic Order
- **`bytes-get(b, i)`:** `(select (wilo_bytes_data b) i)` (guaranteed `0..=255`).
- **`bytes-get-i32-le(b, i)`** (guarded by `0 <= i && i <= len - 4`):
  ```smt2
  (wilo_wrap_i32 (+ (b0) (* 256 (b1)) (* 65536 (b2)) (* 16777216 (b3))))
  ```
  (with symmetric byte order for `-be`, and 8-byte weighted sum + `wilo_wrap_i64` for `i64-le`/`i64-be`).
- **`=` / `<` on `bytes`:** Emits `wilo_bytes_eq` (length + prefix equality) and `wilo_bytes_lt` (strict total order: either a first differing index `k < min(len(a), len(b))` has `a[k] < b[k]`, or `a` is a strict prefix of `b`), plus `Ord` transitivity/irreflexivity axioms (RFC-27) so solvers do not need to unfold the existential on every comparison.
- **`bytes-valid-utf8?(b)`:** Uninterpreted predicate axiomatized for empty, ASCII (`0..=127` everywhere ⇒ valid), concatenation of valid UTF-8, and `bytes-from-str(s)` (always valid!).

---

## 4. UTF-8 `str` (RFC-3)

`str` is represented as `WiloStr` (`(wilo_str_len Int)` + `(wilo_str_data (Array Int Int))`), nominally distinct from `WiloBytes`, with:
- Well-formedness invariant: `0 <= len <= 2147483647`, bytes in `0..=255`, and `(wilo_utf8_valid_seq data len)` always true.
- **String literals:** Constant strings `"abc"` emit exact length and per-index byte constants (`len = 3, data[0] = 97, data[1] = 98, data[2] = 99`), enabling compile-time proof of literal indexing and slicing.
- **UTF-8 boundaries (`str-slice`):** `wilo_utf8_boundary(s, i)` holds iff `i == 0`, `i == len(s)`, or `(select data i)` is not a UTF-8 continuation byte (`not (128 <= byte < 192)`). Since `s` is valid UTF-8, this single quantifier-free byte check is **exact** (necessary and sufficient for a valid codepoint boundary)!
- **`bytes-from-str` / `bytes-to-str`:** Preserve exact length and byte contents; `(bytes-valid-utf8? (bytes-from-str s))` is a built-in theorem, and `(bytes-to-str (bytes-from-str s)) = s`.

---

## 5. End-to-End Example

Proving HAMT node insertion preserves array length and all existing children (RFC-11):

```clojure
(defn ^pure insert-child [^{array i64} xs ^i64 idx ^i64 v] -> (array i64)
  (requires (and (<= 0 idx) (<= idx (array-len xs)) (< (array-len xs) 32)))
  (ensures [res]
    (and (= (array-len res) (+ (array-len xs) 1))
         (= (array-get res idx) v)
         (forall [^i64 j]
           (==> (and (<= 0 j) (< j idx))
                (= (array-get res j) (array-get xs j))))))
  (array-insert xs idx v))
```

`sequences.rs` emits `WiloArr_i64` and the triggered `wilo_arr_insert` axioms (skipping `slice`/`concat`/`remove` since unused). Z3 discharges all bounds checks and all three postcondition conjuncts in `< 15ms`.

---

## 6. Verification Strategy

1. **Array axiom tests (`tests/verify_sequences.rs`):**
   - Verifies `array-make`, `array-get`, `array-set`, `array-push`, `array-slice`, `array-concat`, `array-insert`, `array-remove`, and `(array unit)` (`ArrayTarget::Unit`) length invariants.
   - Verifies off-by-one bugs (`idx <= len` on `array-get`, `idx > len` on `array-insert`) produce `Sat` counterexamples.
2. **`bytes` tests:**
   - Verifies endianness round-trip (`bytes-get-i32-le` on known bytes), out-of-bounds multi-byte read rejection (`i = len - 3` for `i32`), and `bytes-from-str` → `bytes-valid-utf8?` → `bytes-to-str` proof without trapping.
3. **`str` UTF-8 boundary tests:**
   - Proves `(str-slice "hello" 1 4)` safe (ASCII bytes `< 128`), and rejects `(str-slice "한글" 0 1)` with `VcKind::Utf8Boundary` (byte 1 of `"한"` is `0x95`, a continuation byte in `128..192`).
4. **Lazy emission check:** Confirms a VC using only `array-get` does not emit `array-slice`, `array-concat`, `WiloBytes`, or `WiloStr` axioms.
