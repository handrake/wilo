# RFC-46: Formally Verified Persistent HAMT (`std/hashmap.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-11 (`docs/rfcs/rfc-11.md`), RFC-17 (`docs/rfcs/rfc-17.md`), RFC-21 (`docs/rfcs/rfc-21.md`), RFC-23 (`docs/rfcs/rfc-23.md`), RFC-29 (`docs/rfcs/rfc-29.md`), RFC-32 (`docs/rfcs/rfc-32.md`), RFC-37 (`docs/rfcs/rfc-37.md`), RFC-41 (`docs/rfcs/rfc-41.md`), RFC-42 (`docs/rfcs/rfc-42.md`), RFC-43 (`docs/rfcs/rfc-43.md`)
- **Target:** Complete formal verification of Wilo's persistent 32-way bitmap-compressed HAMT (`std/hashmap.wilo`), proving bit-level/sign-bit-safe `popcnt` indexing, hash-prefix consistency, collision-bucket soundness, canonical contraction, bounded depth `<= 13` / 0-allocation lookup, and `(Map k v)` refinement

---

## 1. Summary

Wilo's `std/hashmap.wilo` (RFC-11) implements a persistent 32-way Hash Array Mapped Trie (`HashMap` and `HashNode`) with 32-bit occupancy bitmaps (`popcnt`), `array-insert`/`array-remove` compressed child arrays, eager full-hash `HashCollision` buckets, and canonical contraction on deletion. Unlike `OrdMap`, a HAMT mixes bitvector arithmetic (`shr-u`, `shl`, `bit-and`, `bit-or`, `bit-xor`, `popcnt`, and bit-31 sign-bit wraparound in `(- bit 1i32)`) with recursive structural sharing and hash-collision fallbacks.

RFC-46 specifies the full formal verification of `std/hashmap.wilo`:
1. Proving bit-level safety of `hashmap--slot`, `hashmap--bit`, and `hashmap--index`—including the critical **slot-31 sign-bit case** (`bit = 0x80000000 = -2147483648i32`) where `(- bit 1i32)` produces `0x7FFFFFFF` and `popcnt` yields an index strictly in `0..popcnt(bitmap)`.
2. Formalizing all HAMT structural invariants: bitmap-to-children length equality, hash-prefix consistency at every depth `shift = 5 * d <= 60`, eager `HashCollision` invariants (size `>= 2`, shared 64-bit hash, pairwise-distinct keys), canonical contraction on delete, and exact `len`.
3. Proving termination of `hashmap--two` (`shift <= 60` when `h1 != h2`) and verifying RFC-42 resource budgets: trie depth `<= 13` and **zero-allocation, tail-recursive** `hashmap-get`.
4. Mapping `(HashMap k v)` to `(Map k v)` via `defmodel` and proving functional equivalence for every public API function under RFC-41's `Hash` congruence axiom.

All contracts, invariants, ghost models, and proof lemmas erase completely during normal `wilo build` / `wilo run` with zero runtime overhead.

### Goals (Milestone 46)
- Prove bitvector-level safety of `hashmap--slot`, `hashmap--bit`, and `hashmap--index`, including slot 31 (`bit = 1i32 << 31i32`) and bit-63 (`shift = 60`).
- Formalize and prove bitmap/children length equality, hash-prefix consistency, eager `HashCollision` invariants, canonical deletion contraction, and `hashmap--two` termination.
- Verify RFC-42 resource budgets (`:tail-recursive true :max-depth 13 :max-allocs 0` on `hashmap--get`) and full `(Map k v)` refinement under RFC-41's `Hash` congruence law.

### Non-Goals
- Proving cryptographic hash distribution or HashDoS resistance (deferred to a future keyed-hash RFC).
- Adding `HashSet` or closure-parameterized `HashMapWith`.
- Proving a specific deterministic iteration order across compiler versions (`hashmap-to-array` is proved as a bijection with `@m`, not sorted).

---

## 2. Exact Representation & Bit-Level Invariants

Recall the real types in `std/hashmap.wilo`:

```clojure
(deftype HashNode [k v]
  (HashEmpty)
  (HashLeaf i64 k v)
  (HashBitmap i32 (array (HashNode k v)))
  (HashCollision i64 (array (tuple k v))))

(defrecord HashMap [k v]
  [^i64 len
   ^(HashNode k v) root])
```

### 2.1 `Hash` Congruence Precondition (RFC-41)

Every key type `k` satisfies `Constraint::HASH` (`i32`, `i64`, `bool`, `char`, `unit`, `str`, `bytes`; `f32`/`f64` are excluded by RFC-11). By RFC-41, `(hash k)` is a pure deterministic function obeying congruence:
```clojure
(forall [k1 k2] (==> (= k1 k2) (= (hash k1) (hash k2))))
```
The proof treats `hash` as an **uninterpreted congruent function**—so verification holds regardless of the concrete hash algorithm (SplitMix64 / FNV-1a) and remains valid if hash constants change in future compiler versions.

### 2.2 Bit-Level Safety (`hashmap--slot`, `hashmap--bit`, `hashmap--index`)

In `std/hashmap.wilo` (lines 17–24):
```clojure
(defn ^pure ^total hashmap--slot [^i64 h ^i64 shift] -> i64
  (requires (and (<= 0 shift) (<= shift 60) (= (mod shift 5) 0)))
  (ensures [s] (and (<= 0 s) (<= s 31)
                    (==> (= shift 60) (<= s 15))))
  (bit-and (shr-u h shift) 31))

(defn ^pure ^total hashmap--bit [^i64 h ^i64 shift] -> i32
  (requires (and (<= 0 shift) (<= shift 60) (= (mod shift 5) 0)))
  (ensures [b] (and (= (popcnt b) 1i32)
                    (= b (shl 1i32 (i64->i32 (hashmap--slot h shift))))))
  (shl 1i32 (i64->i32 (hashmap--slot h shift))))

(defn ^pure ^total hashmap--index [^i32 bitmap ^i32 bit] -> i64
  (requires (= (popcnt bit) 1i32))
  (ensures [idx]
    (and (<= 0 idx)
         (<= idx (i32->i64-u (popcnt bitmap)))
         (==> (!= (bit-and bitmap bit) 0i32)
              (< idx (i32->i64-u (popcnt bitmap))))))
  ;; Wrapping two's-complement subtraction (RFC-21 / RFC-23):
  ;; when slot == 31, bit == -2147483648i32 (0x80000000), and (- bit 1i32)
  ;; wraps to 2147483647i32 (0x7FFFFFFF), setting exactly bits 0..30.
  (i32->i64-u (popcnt (bit-and bitmap (- bit 1i32)))))
```

- **Bit-31 sign-bit verification:** Under RFC-21's overflow-checking discipline, `hashmap--index` annotates `(- bit 1i32)` as intentional 32-bit two's-complement bitvector subtraction (RFC-23), discharging `lemma-bitmap-mask-low-bits` and `lemma-popcnt-index-bounds` from `std/spec.wilo` across all 32 bit positions `0..=31` via SMT bitvector (`QF_BV`).
- **Exact slot-to-index bijection:** For any `bitmap` and occupied bit `bit = (shl 1i32 (i64->i32 s))`, `idx = (hashmap--index bitmap bit)` is strictly monotonic in `s` and uniquely identifies child `idx` in `children`.

### 2.3 Structural Trie Invariants (`defspec` and `invariant`)

Let `(prefix-eq? h1 h2 shift)` denote that the lower `shift` bits of `h1` and `h2` are identical (`shift == 0` or `(= (bit-and h1 (- (shl 1 shift) 1)) (bit-and h2 (- (shl 1 shift) 1)))`):

```clojure
(defspec hashmap--collision-wf? [k: Hash v] [^i64 ch entries] -> bool
  (and (>= (array-len entries) 2)
       (forall [^int i]
         (==> (and (<= 0 i) (< i (array-len entries)))
              (= (hash (fst (array-get entries i))) ch)))
       (seq-nodup? (seq-map fst (array-seq entries)))))

(defspec hashmap--node-wf? [k: Hash v] [^int shift ^i64 prefix node] -> bool
  (requires (and (<= 0 shift) (<= shift 65) (= (mod shift 5) 0)))
  (decreases (- 65 shift))
  (match node
    [(HashEmpty) false] ;; Non-root nodes are never HashEmpty!
    [(HashLeaf lh lk _)
     (and (= lh (hash lk))
          (prefix-eq? lh prefix shift))]
    [(HashCollision ch entries)
     (and (prefix-eq? ch prefix shift)
          (hashmap--collision-wf? ch entries))]
    [(HashBitmap bitmap children)
     (let [n (array-len children)]
       (and (<= shift 60)
            (!= bitmap 0i32)
            (= n (i32->i64-u (popcnt bitmap)))
            ;; Canonical contraction: a singleton HashBitmap child must be HashBitmap
            (==> (= n 1)
                 (match (array-get children 0)
                   [(HashBitmap _ _) true]
                   [_ false]))
            ;; Every set bit s maps via hashmap--index to a child whose hashes match prefix | (s << shift)
            (forall [^int s]
              (==> (and (<= 0 s) (< s 32)
                        (!= (bit-and bitmap (shl 1i32 (i64->i32 s))) 0i32))
                   (let [idx (hashmap--index bitmap (shl 1i32 (i64->i32 s)))
                         child-prefix (bit-or prefix (shl s shift))]
                     (hashmap--node-wf? (+ shift 5) child-prefix
                                        (array-get children idx)))))))]))

(invariant HashMap [k: Hash v] [^HashMap m]
  (match m
    [(HashMap len root)
     (and (<= 0 len)
          (< len 9223372036854775807)
          (if (= len 0)
            (= root (HashEmpty))
            (and (hashmap--node-wf? 0 0 root)
                 (= len (hashmap--node-size root)))))]))
```

---

## 3. Termination, Resource Budgets, and Canonical Contraction

### 3.1 Termination of `hashmap--two`

When `hashmap--insert` splits a `HashLeaf` or `HashCollision` with hash `h1` against a new key with hash `h2` (`h1 != h2`) at `shift`, both `h1` and `h2` share the same lower `shift` bits (`(prefix-eq? h1 h2 shift)`). Because `h1 != h2` as 64-bit bitvectors, there exists a minimal bit position `p` with `shift <= p < 64` where `h1` and `h2` differ. Therefore `(hashmap--slot h1 shift') != (hashmap--slot h2 shift')` at `shift' = 5 * (p / 5) <= 60`. This proves `(decreases (- 65 shift))` terminates cleanly before `shift` exceeds `60`!

### 3.2 Resource Budgets (RFC-42): Depth `<= 13` and 0-Allocation Lookup

```clojure
(defn ^pure ^total hashmap--get [node ^i64 shift ^i64 h key]
  (requires (and (<= 0 shift) (<= shift 65) (= (mod shift 5) 0)
                 (= h (hash key))
                 (or (and (= shift 0) (= node (HashEmpty)))
                     (hashmap--node-wf? shift h node))))
  (decreases (- 65 shift))
  (budget :tail-recursive true :max-depth 13 :max-allocs 0)
  (ensures [res] (= res (map-get (hashmap--node-model node) key)))
  ...)
```

- Every recursive call in `hashmap--get` (line 84) is in strict tail position (`return_call`), increments `shift` by `5`, performs **zero** heap allocations (`:max-allocs 0`), and descends at most **13** `HashBitmap` levels (`shift = 0, 5, ..., 60`). On reaching `HashCollision`, `hashmap--collision-get` is likewise tail-recursive with `:max-allocs 0` and `(decreases (- n i))`.
- `hashmap--insert` and `hashmap--remove` also satisfy trie depth `<= 13` (`decreases (- 65 shift)`), and every `array-get`, `array-set`, `array-insert`, and `array-remove` call is statically proved in bounds by `lemma-popcnt-index-bounds`, `lemma-popcnt-bit-or`, and `lemma-popcnt-bit-xor`.

### 3.3 Canonical Contraction on Delete (`hashmap--remove`)

Lines 131–150 of `std/hashmap.wilo` perform two distinct contractions when a recursive delete succeeds:
1. **Child became `HashEmpty`:** Removes `bit` via `bit-xor` and `array-remove children idx`. If `next-len == 0`, returns `HashEmpty`; if `next-len == 1` and the sole remaining child is `HashLeaf` or `HashCollision`, collapses upward into that child; if the sole remaining child is `HashBitmap`, retains `(HashBitmap next-bitmap next-children)` so its bit-prefix level stays aligned!
2. **Child contracted into `HashLeaf`/`HashCollision`:** If `(array-len children) == 1`, collapses upward into `new-child` (preventing a singleton `HashBitmap` wrapping a leaf/collision).
3. **`hashmap--collision-remove` (lines 66–71):** Collapses a 2-entry `HashCollision` to a 1-entry `HashLeaf` (and proves the `next-len == 0` branch is safely unreachable under `(array-len entries) >= 2`, though harmless).

The postcondition of `hashmap--remove` proves that every contraction preserves `(hashmap--node-model new-child) == (map-remove (hashmap--node-model node) key)` and re-establishes `hashmap--node-wf?` (or returns `HashEmpty` only when the subtree is completely empty).

---

## 4. Mathematical Model (`defmodel`) & Public API Contracts

```clojure
(defspec hashmap--node-model [k: Hash v] [node] -> (Map k v)
  (decreases node)
  (match node
    [(HashEmpty) (map-empty)]
    [(HashLeaf _ key val) (map-singleton key val)]
    [(HashBitmap _ children) (hashmap--children-model children 0 (array-len children))]
    [(HashCollision _ entries) (hashmap--entries-model entries 0 (array-len entries))]))

(defmodel (HashMap k v) -> (Map k v) hashmap-model [m]
  (match m
    [(HashMap _ root) (hashmap--node-model root)]))
```

Because distinct set bits in a `HashBitmap` partition keys by disjoint 5-bit hash slices (and `Hash` congruence ensures equal keys map to equal slices), all children of a `HashBitmap` have pairwise-disjoint key sets (`lemma-hamt-children-disjoint`), so `(hashmap--node-size root) == (map-len (hashmap--node-model root))` by `lemma-map-disjoint-union-len`.

| Function | Verified Contract |
| :--- | :--- |
| `hashmap-empty []` | `(= (hashmap-model res) (map-empty))` |
| `hashmap-len [m]` | `(= res (map-len (hashmap-model m)))` |
| `hashmap-empty? [m]` | `(<=> res (= (map-len (hashmap-model m)) 0))` |
| `hashmap-get [m key]` | `(= res (map-get (hashmap-model m) key))`, `:tail-recursive true`, `:max-allocs 0` |
| `hashmap-contains? [m key]` | `(<=> res (map-contains? (hashmap-model m) key))`, `:max-allocs 0` |
| `hashmap-set [m key val]` | `(= (hashmap-model res) (map-insert (hashmap-model m) key val))` |
| `hashmap-remove [m key]` | `(= (hashmap-model res) (map-remove (hashmap-model m) key))` |
| `hashmap-map-values [f m]` | Preserves `len`, trie shape, and keys; maps every `v` to `(f k v)` |
| `hashmap-from-array [arr]` | Last-wins fold of `map-insert` over `(array-seq arr)` |
| `hashmap-to-array [m]` | `(seq-nodup? (seq-map fst (array-seq res)))` and exact entry bijection with `(hashmap-model m)` |
| `hashmap-fold [f init m]` | Visits every `(k, v)` in `(hashmap-model m)` exactly once (equal to `seq-foldl` over `(array-seq (hashmap-to-array m))`) |

---

## 5. End-to-End Example

```clojure
;; Verify with: wilo verify std/spec.wilo std/option.wilo std/hashmap.wilo app.wilo

(defn ^pure ^total cache-put-get [m k v]
  (budget :max-depth 13)
  (ensures [res]
    (and (= res (Some v))
         ;; Original snapshot m is unchanged
         (= (hashmap-get m k) (map-get (hashmap-model m) k))))
  (let [m1 (hashmap-set m k v)]
    (hashmap-get m1 k)))
```

---

## 6. Verification Strategy

1. **Full `std/hashmap.wilo` verification (`wilo verify`):**
   - Discharge all bitvector lemmas (`hashmap--slot`, `hashmap--bit`, `hashmap--index` including `slot == 31`), `hashmap--two` termination, `hashmap--collision-*`, `hashmap--get`/`--insert`/`--remove` (including canonical contraction), `hashmap--to-array-range` divide-and-conquer split (`lo < mid < hi`), and all 11 public API contracts.
   - Verify RFC-42 budgets on `hashmap--get` (`:tail-recursive true :max-depth 13 :max-allocs 0`).
2. **Negative mutation tests (`tests/verify_hashmap.rs`):**
   - Dropping `bit-and bitmap (- bit 1i32)` mask, omitting the `HashBitmap` guard on singleton collapse in `hashmap--remove` (line 141), or forgetting `array-len entries >= 2` in `HashCollision` must fail `wilo verify`.
3. **Zero-overhead erasure & runtime regression:**
   - Assert byte-identical `.wat` output for `examples/hashmap.wilo` and full pass of `tests/collections.rs` (including forced full-hash collision tests) under `wasmtime`.
