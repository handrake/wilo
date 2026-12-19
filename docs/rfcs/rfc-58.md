# RFC-58: Freeze-on-Exit Typed Array Builder (`array-builder`) and Persistent BitSet (`std/bitset.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-3 (`docs/rfcs/rfc-3.md`), RFC-5 (`docs/rfcs/rfc-5.md`), RFC-8 (`docs/rfcs/rfc-8.md`), RFC-11 (`docs/rfcs/rfc-11.md`)
- **Target:** Minimal compiler extension (`(array-builder T)` + `array-slice-copy`) and pure-Wilo `std/bitset.wilo`

---

## 1. Summary

Wilo provides immutable unboxed arrays `(array T)` (RFC-3), single-element `array-insert`/`array-remove` (RFC-11), and a monomorphic freeze-on-exit `bytes-builder` (RFC-8). However, storage-engine structures—such as high-fanout B+Tree nodes (64–256 children), SSTable restart/index arrays, sorted merge buffers, and static filter tables—need to construct polymorphic `(array T)` values incrementally when the final length is unknown upfront (filtering, deduplication, compaction) or when assembling slices from two existing nodes (B+Tree split/merge). Using `array-push` in a loop allocates `O(n²)` elements.

Separately, storage engines require a compact, immutable **BitSet** with hardware-backed `popcnt`, `rank`, `select`, and bitwise set algebra for Bloom filters, null bitmaps, tombstone masks, and page-liveness tracking.

RFC-58 pairs two tightly aligned additions:

1. **Compiler (`(array-builder T)` & `array-slice-copy`):** A polymorphic freeze-on-exit array builder modeled directly on RFC-8 `bytes-builder` (runtime `frozen` flag, **zero-copy freeze** when `len == cap`, single `array.copy` trim when `len < cap`, zero extra WAT when unused), protected by a targeted HM value-restriction rule that preserves full type soundness without lifetimes or borrow checking.
2. **Standard Library (`std/bitset.wilo`):** A purely immutable `BitSet` backed by packed 64-bit little-endian words inside `bytes` (plus a freeze-on-exit `BitSetBuilder` wrapper around `bytes-builder-zeroed`), supporting `O(1)` bit lookup, `O(n/64)` `popcnt`/`rank`/`select`/`next-set`, and bitwise set operations (`and`, `or`, `xor`, `not`, `subset?`).

### Goals
- `O(n)` amortized construction of any polymorphic `(array T)` (including unboxed primitives, GC references, tuples, records, closures, and zero-sized `unit`), with **zero-copy `array-builder-freeze`** when `len == cap`.
- Bulk slice copying (`array-slice-copy`) via WasmGC `array.copy` so B+Tree node splits/merges assemble a new node in a single allocation.
- Sound Hindley-Milner typing for polymorphic `(array-builder T)` via a minimal value-restriction rule in `src/typecheck/infer.rs`.
- Pure immutable `BitSet` with `popcnt` and `rank` backed by RFC-5 `i64.popcnt` / `i64.ctz` and RFC-8 `bytes-get-i64-le`.

### Non-Goals
- General mutable references (`ref`), unrestricted mutable arrays, or aliasing-safe in-place mutation of already-frozen `(array T)` (deferred to RFC-10 uniqueness types).
- Structural `Eq`, `Ord`, or `Hash` on `(array-builder T)` (belongs strictly to `Constraint::Any`).
- Compressed roaring bitmaps or succinct rank/select indexes with `O(1)` lookup directories (buildable on top of `BitSet` in a later RFC if needed).

---

## 2. Motivation for Functional B+Trees, SSTables, and Filters

- **High-fanout persistent B+Trees & SSTable indexes:** Splitting a 128-entry B+Tree node or streaming `N` SSTable restart offsets builds a new `(array Entry)` once and freezes it permanently. With `array-builder-with-capacity` + `array-slice-copy` + `array-builder-freeze`, each node split performs **one** WasmGC array allocation with zero wasted copies, while every frozen node remains 100% immutable and safely shared across snapshots.
- **Bloom filters & page bitmaps:** A 4096-bit Bloom filter or page allocation map occupies only 512 bytes in `BitSet` (`64 × i64` words), allowing `bitset-popcnt` and `bitset-rank` to run in ~64 native Wasm `i64.popcnt` instructions.

---

## 3. Data Representation & Compiler Extension

### 3.1 Type System & HM Value Restriction (`src/types.rs`, `src/typecheck/infer.rs`)

Add `Type::ArrayBuilder(Box<Type>)` (surface type syntax: `(array-builder T)`).
- Belongs only to `Constraint::Any` (rejected by `Eq`, `Ord`, `Hash`, `Num`, `Int`, `Float`).
- **Preventing the ML mutable-reference soundness hole:** Unlike monomorphic `bytes-builder`, `(array-builder-new)` has polymorphic type `forall a. (fn [] (array-builder a))`. If `(let [b (array-builder-new)] ...)` generalized `b` to `forall a. (array-builder a)`, a caller could push an `i64` into `b` and later read a `str` from the same `b`, breaking memory safety.
- **Targeted Soundness Rule (10 lines in `src/typecheck/infer.rs`):** During `let` generalization, collect all type variables occurring inside any `Type::ArrayBuilder(...)` subterm of the binding's inferred type and **exclude them from generalization** (leaving them monomorphic in the enclosing scope; equivalent to the classic ML value restriction scoped to mutable builder types). Any program that instantiates `(array-builder-new)` at one concrete element type (e.g., `(array-builder i64)` or `(array-builder (tuple bytes bytes))`) typechecks seamlessly, while polymorphic builder aliasing is rejected at compile time.

### 3.2 WasmGC Heap Representation (`src/emit_wat/types.rs`)

For each concrete element type `T` where `(array-builder T)` is instantiated (monomorphized via `ArrayTarget::Typed` vs `ArrayTarget::Unit`, matching RFC-3 and RFC-11):

```wat
;; For non-unit T whose immutable array type is $arr_T = (array (mut W)):
(type $arr_builder_T
  (struct
    (field $buf (mut (ref null $arr_T)))
    (field $len (mut i32))
    (field $frozen (mut i32))))

;; For T = unit (zero-sized elision, no backing element array):
(type $arr_builder_unit
  (struct
    (field $len (mut i32))
    (field $frozen (mut i32))))
```

- **GC-reference element handling:** For GC-reference elements `W = (ref null $elem)`, backing capacity is allocated with `array.new_default $arr_T` (unused slots `[len, cap)` hold `ref.null`). Reads on valid indices `0 <= i < len` apply `ref.as_non_null`, identical to RFC-3 `(array T)`.
- **Capacity growth:** Starts at `8` when capacity is `0`, doubles clamped to `i32::MAX`, copies `0..len` via `array.copy`.
- **Zero-copy freeze (`array-builder-freeze b`):**
  1. Trap (`unreachable`) if `b.$frozen != 0`.
  2. Set `b.$frozen = 1`.
  3. Extract `arr = ref.as_non_null(b.$buf)` and `n = b.$len`; clear `b.$buf = ref.null $arr_T`.
  4. If `n == (array.len arr)`, return `arr` directly (**zero copy**).
  5. Otherwise allocate `$arr_T` of length `n`, `array.copy` `0..n`, and return it.
- **Post-freeze safety:** Every `array-builder-*` operation and `array-slice-copy` traps with `unreachable` if `b.$frozen != 0`.
- **Lazy emission:** Zero `$arr_builder_*` types or helper functions are emitted unless the program uses `(array-builder T)` for that `T`.

### 3.3 `BitSet` Representation (`std/bitset.wilo`)

```clojure
;; Pure immutable bitset of `num-bits` bits stored in packed little-endian 64-bit words.
;; Invariant: (bytes-len words) == (* (shr-u (+ num-bits 63) 6) 8)
;; Invariant: all padding bits at positions >= num-bits in the final word are strictly 0.
(defrecord BitSet
  [^i64 num-bits
   ^bytes words])

;; Freeze-on-exit builder for O(1) per-bit construction (Bloom filters, page bitmaps).
(defrecord BitSetBuilder
  [^i64 num-bits
   ^bytes-builder words])
```

Maintaining the **zero-padding-bits invariant** ensures `bitset-popcnt`, `bitset-eq?`, `bitset-subset?`, `bitset-and`, `bitset-or`, `bitset-xor`, and `bitset-not` operate cleanly on full 64-bit words (`bytes-get-i64-le`), with only `bitset-not` masking the final word by `(- (shl 1 rem) 1)`.

---

## 4. Public API & Type Signatures

### 4.1 Compiler Built-ins (`array-builder`)

| Built-in | Polymorphic Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `array-builder-new` | `forall a. (fn [] (array-builder a))` | `O(1)` | Creates an empty builder with capacity `0` |
| `array-builder-with-capacity` | `forall a. (fn [i64] (array-builder a))` | `O(cap)` | Preallocates `cap` slots (`0 <= cap <= i32::MAX`) |
| `array-builder-len` | `forall a. (fn [(array-builder a)] i64)` | `O(1)` | Current length; traps if frozen |
| `array-builder-get` | `forall a. (fn [(array-builder a) i64] a)` | `O(1)` | Element at `i`; traps if frozen or out of bounds |
| `array-builder-set` | `forall a. (fn [(array-builder a) i64 a] unit)` | `O(1)` | Overwrites element at `i` (`0 <= i < len`); traps if frozen or OOB |
| `array-builder-push` | `forall a. (fn [(array-builder a) a] unit)` | `O(1)` amort. | Appends `val`, growing capacity if needed; traps if frozen |
| `array-builder-push-array` | `forall a. (fn [(array-builder a) (array a)] unit)` | `O(m)` | Appends all elements of `src` via `array.copy`; traps if frozen |
| `array-slice-copy` | `forall a. (fn [(array-builder a) (array a) i64 i64] unit)` | `O(len)` | Appends `src[start .. start + len]` via single `array.copy`; traps if frozen or OOB |
| `array-builder-freeze` | `forall a. (fn [(array-builder a)] (array a))` | `O(1)` or `O(n)` | Marks frozen, returns immutable `(array a)` (zero-copy when `len == cap`) |

### 4.2 Pure-Wilo `BitSet` API (`std/bitset.wilo`)

Dependencies: `std/option.wilo`, `std/result.wilo`. Destructures records via `match`; internal helpers use `bitset--*`.

| Function | Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `bitset-empty` | `(fn [] BitSet)` | `O(1)` | Empty 0-bit `BitSet` |
| `bitset-zeros` | `(fn [i64] BitSet)` | `O(n/64)` | `n`-bit `BitSet` with all bits cleared |
| `bitset-from-bytes` | `(fn [i64 bytes] (Option BitSet))` | `O(n/64)` | Validates byte length and masks trailing padding bits |
| `bitset-len` | `(fn [BitSet] i64)` | `O(1)` | Number of addressable bits (`num-bits`) |
| `bitset-get?` | `(fn [BitSet i64] bool)` | `O(1)` | Returns bit `i` (`false` if out of bounds, or traps via `bitset-get-unchecked?`) |
| `bitset-set` | `(fn [BitSet i64] BitSet)` | `O(n/64)` | Returns new immutable `BitSet` with bit `i` set to `1` |
| `bitset-clear` | `(fn [BitSet i64] BitSet)` | `O(n/64)` | Returns new immutable `BitSet` with bit `i` set to `0` |
| `bitset-toggle` | `(fn [BitSet i64] BitSet)` | `O(n/64)` | Returns new immutable `BitSet` with bit `i` flipped |
| `bitset-popcnt` | `(fn [BitSet] i64)` | `O(n/64)` | Total number of `1` bits using `i64.popcnt` |
| `bitset-rank` | `(fn [BitSet i64] i64)` | `O(idx/64)` | Count of `1` bits strictly below index `idx` (`[0, idx)`) |
| `bitset-select` | `(fn [BitSet i64] (Option i64))` | `O(n/64)` | Index of the `k`-th `1` bit (`0`-indexed), or `(None)` |
| `bitset-next-set` | `(fn [BitSet i64] (Option i64))` | `O(n/64)` | Lowest index `>= start` with bit `1` using `ctz`, or `(None)` |
| `bitset-and` / `bitset-or` / `bitset-xor` | `(fn [BitSet BitSet] BitSet)` | `O(n/64)` | Word-wise bitwise set intersection / union / symmetric diff |
| `bitset-not` | `(fn [BitSet] BitSet)` | `O(n/64)` | Bitwise complement with trailing padding bits masked to `0` |
| `bitset-subset?` | `(fn [BitSet BitSet] bool)` | `O(n/64)` | `true` iff every set bit in `a` is set in `b` |
| `bitset-eq?` | `(fn [BitSet BitSet] bool)` | `O(n/64)` | `true` iff equal `num-bits` and identical words (`= words_a words_b`) |
| `bitset-to-bytes` | `(fn [BitSet] bytes)` | `O(1)` | Returns underlying packed little-endian `bytes` (zero copy) |
| `bitset-builder-new` | `(fn [i64] BitSetBuilder)` | `O(n/64)` | Zeroed builder of `num-bits` bits |
| `bitset-builder-set` / `bitset-builder-clear` | `(fn [BitSetBuilder i64] unit)` | `O(1)` | Mutates bit `i` in place before freeze |
| `bitset-builder-get?` | `(fn [BitSetBuilder i64] bool)` | `O(1)` | Reads bit `i` before freeze |
| `bitset-builder-freeze` | `(fn [BitSetBuilder] BitSet)` | `O(1)` | Zero-copy freeze into immutable `BitSet` |

---

## 5. Complexity & Pure-Functional Invariants

1. **Observable purity:** Once frozen, `(array T)` and `BitSet` are strictly immutable and freely shared across snapshots, closures, and persistent trees. Builders cannot be mutated after freeze.
2. **Zero-copy freeze:** Preallocating with `array-builder-with-capacity exact_n` or `bitset-builder-new num_bits` guarantees `len == cap`, so freezing transfers ownership directly to the immutable value with **zero copying**.
3. **Word-level parallelism:** `BitSet` performs 64 bits per iteration using native Wasm `i64` bitwise ops, `popcnt`, and `ctz`.
4. **Tail recursion:** All word-scanning helpers in `std/bitset.wilo` are tail-recursive (`return_call`).

---

## 6. Example Usage

```clojure
;; B+Tree node split using `array-builder` + `array-slice-copy` and a Bloom filter via `BitSet`
(defn split-array [xs ^i64 mid] -> (tuple (array i64) (array i64))
  (let [n (array-len xs)
        lb (array-builder-with-capacity mid)
        rb (array-builder-with-capacity (- n mid))]
    (array-slice-copy lb xs 0 mid)
    (array-slice-copy rb xs mid (- n mid))
    (tuple (array-builder-freeze lb) (array-builder-freeze rb))))

(defn main []
  (match (split-array (array 10 20 30 40 50) 2)
    [(tuple left right)
     (do
       (assert (= (array-len left) 2))
       (assert (= (array-len right) 3))
       (assert (= (array-get right 0) 30)))])
  (let [bb (bitset-builder-new 130)]
    (bitset-builder-set bb 0)
    (bitset-builder-set bb 63)
    (bitset-builder-set bb 64)
    (bitset-builder-set bb 129)
    (let [bs (bitset-builder-freeze bb)]
      (assert (= (bitset-popcnt bs) 4))
      (assert (= (bitset-rank bs 64) 2))
      (assert (= (option-unwrap-or (bitset-select bs 2) -1) 64))
      (assert (= (option-unwrap-or (bitset-next-set bs 65) -1) 129))
      (println "RFC58_OK"))))
```

---

## 7. Testing & Verification Plan

1. **Compiler & soundness tests (`tests/diagnostics.rs`, `tests/sequences.rs`):**
   - Reject generalizing a `let`-bound `(array-builder-new)` across two incompatible element types (`i64` and `str`), verifying the value-restriction rule closes the ML mutable-reference hole.
   - Reject `=`, `<`, and `hash` on `(array-builder T)`.
   - Verify zero `$arr_builder_*` WAT emitted when unused.
   - Runtime tests across primitive (`i64`), GC-reference (`str`, `bytes`, closures, records), and zero-sized `unit` (`(array-builder unit)`): growth across reallocations, `array-builder-set`, `array-slice-copy` (empty, full, middle), zero-copy freeze (`len == cap`) vs trimmed freeze (`len < cap`), and runtime traps on OOB or post-freeze access / double-freeze.
2. **`std/bitset.wilo` runtime tests (`tests/storage_bitset.rs`):**
   - Non-multiple-of-64 bit lengths (`0`, `1`, `63`, `64`, `65`, `127`, `130`, `4096`), verifying padding-bit zeroing after `bitset-not` and `bitset-from-bytes`.
   - `bitset-popcnt`, `bitset-rank` across word boundaries, `bitset-select`, `bitset-next-set`, and algebraic identities (`and`, `or`, `xor`, `not`, `subset?`, De Morgan's laws).
   - Builder freeze immutability and post-freeze trap behavior.
