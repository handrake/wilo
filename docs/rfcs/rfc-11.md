# RFC-11: Built-in `Hash` Constraint, Array Insert/Remove, and Persistent HAMT `HashMap` (`std/hashmap.wilo`)

- **Status:** Implemented
- **Date:** 2026-12-18
- **Depends on:** RFC-2 (`docs/rfcs/rfc-2.md`), RFC-3 (`docs/rfcs/rfc-3.md`), RFC-4 (`docs/rfcs/rfc-4.md`), RFC-5 (`docs/rfcs/rfc-5.md`), RFC-6 (`docs/rfcs/rfc-6.md`), RFC-8 (`docs/rfcs/rfc-8.md`)
- **Target:** Minimal compiler extension (`Constraint::HASH`, `hash`, `array-insert`, `array-remove`) plus a pure-Wilo persistent 32-way HAMT `std/hashmap.wilo`

---

## 1. Summary

Wilo currently provides persistent `(Vec a)` (RFC-6) and persistent AVL-tree `(OrdMap k v)` (RFC-7), plus packed immutable `bytes` (RFC-8). When keys do not need sorted order or range scans—such as symbol tables, caches, intern tables, frequency maps, and key-value lookups—a hash-indexed map avoids `O(log n)` key comparisons and tree rebalancing.

Because Wilo is purely immutable and does not have typeclasses/traits, RFC-11 pairs a minimal compiler extension (following the existing `Constraint::Prims(u16)` + monomorphization pipeline) with a pure-Wilo standard library module:

1. **Compiler (`Constraint::HASH` & `hash`):** Adds a `Hash` constraint covering `i32`, `i64`, `bool`, `char`, `unit`, `str`, and `bytes`, plus a single polymorphic `(hash x) -> i64` built-in compiled via monomorphization to direct Wasm calls (zero boxing, zero `call_ref` indirection, zero extra WAT when unused).
2. **Compiler (`array-insert` & `array-remove`):** Adds two single-allocation immutable array primitives backed by WasmGC `array.copy`, eliminating redundant intermediate allocations during HAMT node updates.
3. **Standard library (`std/hashmap.wilo`):** Implements a persistent **32-way Hash Array Mapped Trie (HAMT)** (`(HashMap k v)`) with 32-bit bitmap compression (`popcnt`), path copying, structural sharing (`O(1)` snapshots), explicit full-hash collision buckets, and a `(hashmap k1 v1 ...)` constructor macro matching `OrdMap`'s API.

### Goals (Milestone 11)
- Keep the compiler extension small, `std`-only, and strictly consistent with Wilo's existing constrained Rank-1 HM system (`src/types.rs` `Constraint::Prims(u16)`).
- Emit **zero** extra WAT helpers when `hash`, `array-insert`, or `array-remove` are not used (and emit per-type hash helpers only for the key kinds actually hashed).
- Provide `O(log₃₂ n) ≈ O(1)` lookup, insert, and remove for `(HashMap k v)` with `O(1)` `len` and free `O(1)` persistent snapshots.
- Support **any** value type `v` (including closures, nested collections, and zero-sized `unit`) without extra constraints.
- Mirror `std/ordmap.wilo` naming, argument order, `Option` conventions, and `defmacro` constructor ergonomics.

### Non-Goals (Deferred to Future RFCs)
- Hashing floating-point primitives (`f32`, `f64`), which raise `NaN` equality and `-0.0`/`+0.0` normalization subtleties (callers may encode canonical bits via `bytes` if needed).
- Structural derivation of `Hash`/`Eq` for user-defined records, ADTs, or tuples, or a general trait/typeclass system.
- Closure-parameterized maps (`HashMapWith` taking explicit `hash-fn`/`eq-fn`) or `(HashSet k)`.
- Cryptographic / HashDoS-resistant randomized hashing (WASI `random_get` is not yet imported in `wasi_prelude.wat`; RFC-11 uses a deterministic fixed-seed hash).
- Transient builders or in-place mutation optimizations (deferred to RFC-10 uniqueness types or a future transient RFC).
- A module/import system or `defn-` visibility modifiers.

---

## 2. Compiler Extensions

### 2.1 `Constraint::HASH` (`src/types.rs`)

Using the 16-bit primitive mask introduced in RFC-8, define:

```rust
const MASK_HASH: u16 = MASK_INT | BIT_BOOL | BIT_CHAR | BIT_UNIT | BIT_STR | BIT_BYTES;

impl Constraint {
    pub const HASH: Constraint = Constraint::Prims(MASK_HASH);
}
```

- Format `Constraint::Prims(MASK_HASH)` as `"Hash"` in `Display`.
- `f32`, `f64`, and `bytes-builder` are intentionally excluded.
- `MASK_HASH` interacts with the existing lattice automatically via `Constraint::intersect`:
  - `HASH ∩ EQ = HASH` (using `hash` and `=` on the same key yields `Hash`).
  - `HASH ∩ INT = INT` and `HASH ∩ NUM = INT` (unannotated integer keys default to `i64` at monomorphization time).
  - `HASH ∩ FLOAT = ∅` (float keys are rejected at typecheck time).
- `Constraint::HASH.default_prim()` returns `None` (unconstrained empty maps require contextual typing or `(as (HashMap i64 ...) (hashmap-empty))`, matching `OrdMap` and `Vec`).

### 2.2 `hash` Built-in

| Built-in | Polymorphic Type | Semantics |
| :--- | :--- | :--- |
| `hash` | `forall (a: Hash). (fn [a] i64)` | Returns a deterministic 64-bit hash of `x` |

- **Contract:** Within a single program execution, `(= a b)` implies `(= (hash a) (hash b))`. The reverse does not hold (collisions are possible). Exact hash values are an internal implementation detail and are not guaranteed to stay identical across compiler versions.
- **Lazy emission flags (`src/lower/mod.rs`, `src/lower/monomorphize.rs`):**
  - `uses_hash_i64: bool` — set when `hash` is instantiated at `I32`, `I64`, `Bool`, or `Char`.
  - `uses_hash_str: bool` — set when `hash` is instantiated at `Str` (also implies `uses_strings = true`).
  - `uses_hash_bytes: bool` — set when `hash` is instantiated at `Bytes` (also implies `uses_bytes = true`).
- **WAT emission (`src/emit_wat/expr.rs`):**

| Concrete `operand_ty` | Emitted WAT |
| :--- | :--- |
| `I64` | emit `arg`, `call` / `return_call $hash_i64` |
| `I32 \| Bool \| Char` | emit `arg`, `i64.extend_i32_u`, `call` / `return_call $hash_i64` |
| `Unit` | emit `arg` (preserving side effects), `i64.const 0` |
| `Str` | emit `arg`, `call` / `return_call $hash_str` |
| `Bytes` | emit `arg`, `call` / `return_call $hash_bytes` |

*(Because `$str` and `$bytes` are nominally distinct `(array (mut i8))` types in WasmGC, `$hash_str` and `$hash_bytes` are emitted as separate functions taking `(ref $str)` and `(ref $bytes)` respectively.)*

- **Initial hash algorithms (`src/emit_wat/runtime.rs` / `src/emit_wat/wat/`):**
  - `$hash_i64`: SplitMix64 finalizer (good avalanche across all 64 bits so low 5-bit HAMT slices distribute evenly even for sequential integer keys).
  - `$hash_str` / `$hash_bytes`: 64-bit FNV-1a (`offset = 0xcbf29ce484222325`, `prime = 0x100000001b3`) over unsigned `array.get_u` bytes without per-byte bounds checks, passed through `$hash_i64` (SplitMix64 finalizer) so short/prefix-similar keys achieve strong avalanche in the low bits.
- Because `hash` is registered in `Builtin::from_name`, redefining it via `defn`, `defmacro`, `defrecord`, or `deftype` is rejected automatically, and passing `hash` as a first-class value uses the existing `get_or_make_builtin_wrapper`.

### 2.3 `array-insert` and `array-remove` Built-ins

HAMT node updates frequently insert or remove a single element in a compressed array of length `0..=32`. Implementing these via `array-slice` + `array-concat` allocates multiple intermediate arrays per tree level. RFC-11 adds two polymorphic built-ins to `Builtin` and `ArrayHelper` (`src/lower/mod.rs`, `src/emit_wat/runtime.rs`):

| Built-in | Polymorphic Type | Semantics |
| :--- | :--- | :--- |
| `array-insert` | `forall a. (fn [(array a) i64 a] (array a))` | Returns a new array with `val` inserted at index `i`, shifting `i..len` right by 1. Traps if `i < 0`, `i > len`, or `len + 1 > i32::MAX`. |
| `array-remove` | `forall a. (fn [(array a) i64] (array a))` | Returns a new array with element `i` removed, shifting `(i + 1)..len` left by 1. Traps if `i < 0` or `i >= len`. |

- For typed arrays (`ArrayTarget::Typed`), each helper allocates one array via `array.new_default` and copies the prefix `[0, i)` and suffix `[i, len)` (or `[i + 1, len)`) using two `array.copy` instructions.
- For zero-sized `unit` arrays (`ArrayTarget::Unit`), element values are elided and the helper performs the same bounds/overflow checks before returning `(struct.new $arr_unit (len ± 1))`.

---

## 3. `std/hashmap.wilo` Design & Surface

### 3.1 Layout & Namespace Conventions

`std/hashmap.wilo` lives under `std/` and is loaded after `std/option.wilo`:

```sh
wilo run std/option.wilo std/hashmap.wilo app.wilo
```

- Depends only on `std/option.wilo` (for `Option`, `Some`, and `None`).
- Internal helpers use the double-hyphen prefix `hashmap--*`; `HashNode`, `HashEmpty`, `HashLeaf`, `HashBitmap`, and `HashCollision` are internal representation types and must not be constructed or matched by callers.
- Public functions destructure `HashMap` via `match` rather than unqualified `(get m field)` so user records sharing field names (`len`, `root`) never cause field-inference ambiguity.

### 3.2 HAMT Representation & Invariants

```clojure
;; Internal HAMT node (do not construct or match directly).
(deftype HashNode [k v]
  (HashEmpty)
  (HashLeaf i64 k v)                        ;; full hash, key, value
  (HashBitmap i32 (array (HashNode k v)))   ;; 32-bit occupancy bitmap, packed children
  (HashCollision i64 (array (tuple k v))))  ;; shared full hash, distinct keys

(defrecord HashMap [k v]
  [^i64 len
   ^(HashNode k v) root])
```

Invariants:
1. **Bit-partitioning:** At depth `d` (`shift = d * 5`, `0 <= shift <= 60`), a key with hash `h` maps to 5-bit slot `s = (bit-and (shr-u h shift) 31)` and bit mask `bit = (shl 1i32 (i64->i32 s))`.
   - With 64-bit hashes, `shift` reaches at most `60` (13 levels max; typical height for 1M entries is `log₃₂(1_000_000) ≈ 4`).
2. **Bitmap compression:** Every `(HashBitmap bitmap children)` satisfies `(array-len children) == (i32->i64-u (popcnt bitmap))`. No element of `children` is `HashEmpty`. The child for an occupied `bit` resides at `idx = (i32->i64-u (popcnt (bit-and bitmap (- bit 1i32))))`.
3. **Eager collision grouping:** `HashCollision` is formed as soon as two distinct keys share the **exact same 64-bit hash** (without creating unnecessary intermediate `HashBitmap` levels down to `shift = 60`). Every `HashCollision` stores **at least 2** entries, all with identical `hash` and pairwise-distinct keys.
4. **Canonical contraction:**
   - `HashEmpty` only appears at `root` (when `len == 0`).
   - A `HashBitmap` never has 0 children, and never has 1 child that is `HashLeaf` or `HashCollision` (after deletion, such a node is collapsed upward into its sole child).
   - A `HashCollision` reduced to 1 entry is collapsed back into `HashLeaf`.
5. **Exact length:** `len` equals the exact number of stored `(k, v)` pairs across `root`.

### 3.3 Core Algorithms
- **Slot & index helpers:**
  ```clojure
  (defn hashmap--bit [^i64 h ^i64 shift] -> i32
    (shl 1i32 (i64->i32 (bit-and (shr-u h shift) 31))))

  (defn hashmap--index [^i32 bitmap ^i32 bit] -> i64
    (i32->i64-u (popcnt (bit-and bitmap (- bit 1i32)))))
  ```
- **Lookup (`hashmap-get`, `hashmap-contains?`):** Computes `h = (hash key)` once and descends via tail recursion (`return_call`, zero allocations), checking `(= lk key)` on `HashLeaf` (after checking `(= lh h)`) or linearly scanning `HashCollision`.
- **Insert/Update (`hashmap-set`):** Internal helper `hashmap--insert` returns `(tuple (HashNode k v) bool)` indicating whether a new key was inserted:
  - `HashEmpty` → `(HashLeaf h key val)`, `true`.
  - `HashLeaf lh lk lv`:
    - `lh == h` and `lk == key` → `(HashLeaf h key val)`, `false` (overwrite).
    - `lh == h` and `lk != key` → `(HashCollision h (array (tuple lk lv) (tuple key val)))`, `true`.
    - `lh != h` → build a `HashBitmap` at `shift` containing the two leaves (recursing to `shift + 5` if they collide on the current 5-bit slice).
  - `HashBitmap bitmap children`:
    - Bit unset → `array-insert` a new `HashLeaf` at `idx`, update `bitmap`, return `true`.
    - Bit set → recurse on `(array-get children idx)` at `shift + 5` and replace via `array-set`.
  - `HashCollision ch entries`:
    - `ch == h` → overwrite matching key via `array-set` (`false`) or append via `array-push` (`true`).
    - `ch != h` → build a `HashBitmap` at `shift` separating the existing `HashCollision` and the new `HashLeaf` (recursing to `shift + 5` if they share the same 5-bit slice).
- **Delete (`hashmap-remove`):** Internal helper `hashmap--remove` returns `(tuple (HashNode k v) bool)` indicating whether a key was removed, using `array-remove` and maintaining the canonical contraction invariants above.
- **Traversal (`hashmap-fold`, `hashmap-map-values`):** Deterministic pre-order traversal of the trie (bit order `0..31` inside each `HashBitmap`, array order inside `HashCollision`). *Iteration order is hash-dependent and not guaranteed to be sorted or stable across compiler versions.*
- **Conversions (`hashmap-from-array`, `hashmap-to-array`):**
  - `hashmap-from-array` inserts `(k, v)` pairs left-to-right (last duplicate wins).
  - `hashmap-to-array` materializes entries via divide-and-conquer `array-concat` over the 32-way trie (`O(n log₃₂ n)` without depending on `std/vec.wilo`).

### 3.4 Public API

#### Constructor Macro
```clojure
(defmacro hashmap--from
  ([acc] acc)
  ([acc k v rest ...] (hashmap--from (hashmap-set acc k v) rest ...)))

(defmacro hashmap [args ...]
  (hashmap--from (hashmap-empty) args ...))
```
- Evaluates key/value pairs left-to-right; duplicate keys overwrite earlier entries (last wins).
- Odd argument counts (e.g., `(hashmap "a" 1 "b")`) are rejected at macro-expansion time.

#### Functions

| Function | Polymorphic Type | Expected Time | Semantics |
| :--- | :--- | :--- | :--- |
| `hashmap-empty` | `forall k v. (fn [] (HashMap k v))` | `O(1)` | Returns an empty `HashMap` |
| `hashmap-len` | `forall k v. (fn [(HashMap k v)] i64)` | `O(1)` | Returns number of entries |
| `hashmap-empty?` | `forall k v. (fn [(HashMap k v)] bool)` | `O(1)` | Returns `true` iff `len == 0` |
| `hashmap-get` | `forall (k: Hash) v. (fn [(HashMap k v) k] (Option v))` | `O(log₃₂ n)` | `(Some val)` for `k`, or `(None)` |
| `hashmap-contains?` | `forall (k: Hash) v. (fn [(HashMap k v) k] bool)` | `O(log₃₂ n)` | `true` iff `k` is present |
| `hashmap-set` | `forall (k: Hash) v. (fn [(HashMap k v) k v] (HashMap k v))` | `O(log₃₂ n)` | Inserts or overwrites `k -> v` |
| `hashmap-remove` | `forall (k: Hash) v. (fn [(HashMap k v) k] (HashMap k v))` | `O(log₃₂ n)` | Removes `k` if present (no-op otherwise) |
| `hashmap-fold` | `forall k v a. (fn [(fn [a k v] a) a (HashMap k v)] a)` | `O(n)` | Folds `f(acc, k, v)` in trie order |
| `hashmap-map-values` | `forall k v w. (fn [(fn [k v] w) (HashMap k v)] (HashMap k w))` | `O(n)` | Transforms values in trie order |
| `hashmap-from-array` | `forall (k: Hash) v. (fn [(array (tuple k v))] (HashMap k v))` | `O(n log₃₂ n)` | Builds a `HashMap` left-to-right (last duplicate wins) |
| `hashmap-to-array` | `forall k v. (fn [(HashMap k v)] (array (tuple k v)))` | `O(n log₃₂ n)` | Materializes all `(k, v)` entries as an array |

---

## 4. Alternatives Considered

1. **Zero-compiler-change `HashMap` with stored `hash-fn` / `eq-fn` closures:**
   - Avoids adding `Constraint::HASH` and supports arbitrary user-defined key types immediately, but incurs `call_ref` indirection on every lookup/insert, forces callers to pass or select a key-specific constructor (`hashmap-empty-str`, `hashmap-empty-bytes`, ...), and hashes `str` byte-by-byte through bounds-checked `str-byte-at`. A `HashMapWith` variant can still be added later in `std/` without changing `HashMap`.
2. **Open addressing (SwissTable / linear probing):**
   - Faster for mutable maps, but incompatible with Wilo's pure immutability without copying the entire backing table on every write.
3. **Emulating `array-insert` / `array-remove` via `array-slice` + `array-concat`:**
   - Works without compiler changes, but allocates 2–3 temporary arrays on every HAMT node insert/remove. `array-insert` and `array-remove` reuse the existing `ArrayHelper` codegen cleanly and also benefit `std/vec.wilo` and user code.

---

## 5. End-to-End Example

```clojure
;; Run with: wilo run std/option.wilo std/hashmap.wilo examples/hashmap.wilo

(defn main []
  (let [m0 (hashmap "alice" 10 "bob" 20 "carol" 30)
        m1 (hashmap-set m0 "bob" 25)
        m2 (hashmap-remove m1 "alice")
        total (hashmap-fold (fn [acc _ v] (+ acc v)) 0 m2)]
    ;; Persistent snapshot m0 is untouched
    (assert (= (option-unwrap-or (hashmap-get m0 "bob") -1) 20))
    (assert (= (option-unwrap-or (hashmap-get m1 "bob") -1) 25))
    (assert (hashmap-contains? m0 "alice"))
    (assert (not (hashmap-contains? m2 "alice")))
    (assert (= (hashmap-len m2) 2))
    (assert (= total 55))
    (println "RFC11_OK")))
```

---

## 6. Verification Strategy

1. **Compiler & diagnostic tests (`src/types.rs`, `tests/diagnostics.rs`):**
   - `Constraint::HASH` membership, intersection (`HASH ∩ EQ = HASH`, `HASH ∩ INT = INT`, `HASH ∩ FLOAT = ∅`), and `Display`.
   - Rejects `hash` on `f32`, `f64`, `bytes-builder`, and compound/function types.
   - Rejects redefining `hash`, `array-insert`, and `array-remove` via `defn` / `defmacro`.
   - Verifies programs not using `hash` emit no `$hash_*` helpers, and using `hash` on `i64` only emits no `$hash_str` / `$hash_bytes`.
2. **`hash`, `array-insert`, `array-remove` runtime tests (`tests/sequences.rs`):**
   - `hash` determinism and first-class wrapper usage across `i32`, `i64`, `bool`, `char`, `unit` (preserving side-effect evaluation order), `str`, and `bytes`.
   - `array-insert` at start, middle, end, and empty array; `array-remove` at start, middle, end, and singleton array; `unit` arrays; traps on out-of-bounds indices.
3. **`std/hashmap.wilo` runtime tests (`tests/collections.rs`):**
   - Empty map, single insert/overwrite/remove, removing missing keys, and shrinking back to empty.
   - Multi-level HAMT insertions and deletions (`n = 1..2000`) verifying exact `len`, lookup of every present/removed key, and structural snapshot persistence.
   - Key polymorphism: `i32`, `i64`, `bool`, `char`, `unit`, `str`, and `bytes` keys; `unit`, closure, and nested `HashMap` values; user record with `len`/`root` fields causing no ambiguity.
   - **Full-hash collision handling:** white-box unit test constructing `HashCollision` (or inserting via internal helper with an identical forced 64-bit hash) covering 2-key promotion, 3-key append, overwrite, missing-key lookup, and deletion collapsing back to `HashLeaf` and `HashEmpty`, plus separating a `HashCollision` from a distinct-hash `HashLeaf`.
   - `hashmap-fold`, `hashmap-map-values`, `hashmap-from-array`, `hashmap-to-array` round-trips.
   - `hashmap` macro (empty, duplicate last-wins, odd-arity expansion error) and `expand_sources_to_source` round-trip.
4. **Example & benchmark:** `examples/hashmap.wilo` printing `RFC11_OK`, and `bench/micro_tests/hashmap_ops.wilo` (using `;; depends: std/option.wilo std/hashmap.wilo`) passing `python3 bench/bench.py --smoke`.
