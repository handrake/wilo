# RFC-62: Persistent Adaptive Radix Tree for Byte Keys (`std/art.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-6 (`docs/rfcs/rfc-6.md`), RFC-8 (`docs/rfcs/rfc-8.md`), RFC-11 (`docs/rfcs/rfc-11.md`), RFC-54 (`docs/rfcs/rfc-54.md`), RFC-58 (`docs/rfcs/rfc-58.md`), RFC-59 (`docs/rfcs/rfc-59.md`)
- **Target:** Pure-Wilo persistent path-compressed Adaptive Radix Tree (`std/art.wilo`) specialized for `bytes` / `BytesView` keys with 4-tier WasmGC nodes and prefix range scans

---

## 1. Summary

Comparison-based ordered maps (`OrdMap`, `BTreeMap`) compare full byte slices at every tree level, costing `O(L log n)` byte comparisons when keys share long prefixes. RFC-62 introduces **`std/art.wilo`**, a purely functional **Persistent Adaptive Radix Tree** (`(ArtMap v)`) specialized for `bytes` and `BytesView` (RFC-54) keys.

Following Leis et al.'s Adaptive Radix Tree design adapted for WasmGC immutability, `ArtMap` combines **path compression**, **lazy expansion**, and **4 adaptive node sizes (`Node4`, `Node16`, `Node48`, `Node256`)** to achieve `O(key-len)` lookup, insert, and delete independent of the total entry count `n`, while preserving free `O(1)` snapshots and lexicographic byte-order range/prefix scans.

### Goals
- Provide `O(key-len)` point lookup, insert, and delete independent of map cardinality `n`.
- Eliminate redundant prefix comparisons and storage for structured keys (composite table/tenant/path/MVCC keys) using zero-copy `BytesView` (RFC-54) compressed prefixes.
- Support arbitrary binary keys including **keys that are proper prefixes of other keys** (e.g., `"a"` and `"ab"`, or keys containing `0x00` bytes) without sentinel hacks.
- Support `O(prefix-len + r)` prefix scans (`art-cursor-prefix`) and seekable lexicographic range scans (`art-cursor-seek-ge`) implementing RFC-59's `(OrdCursor bytes v)`.
- Preserve 100% pure immutability, structural sharing, and zero compiler changes.

### Non-Goals
- Generic `k : Ord` keys (use `std/btree.wilo` for `i64`/`f64`/`char`; callers may encode composite keys to `bytes` via RFC-55 to store them in `ArtMap`).
- SIMD-accelerated `Node16` comparisons (Wasm SIMD is outside Wilo's current target; `Node16` uses unrolled/binary search over packed 16-byte `$bytes`).
- Mutable in-place node updates.

---

## 2. Motivation for Functional KV / LSM / MemTable

Modern KV engines store heavily prefixed binary keys:
- Multi-tenant paths (`/tenant-0042/db-prod/users/u-918273`),
- Composite SQL index keys (`table_id || index_id || col1 || col2 || pk`), and
- MVCC internal keys (`user_key || ~seqno` from RFC-65), where dozens of historical versions share an identical `user_key` prefix and differ only in the trailing 8 bytes.

In an `ArtMap`, shared prefixes collapse into a single zero-copy `BytesView` on an inner node, and descending to a key touches each byte at most once. For prefix-heavy MemTable workloads, `ArtMap` serves as a drop-in alternative backend alongside `BTreeMap` in RFC-65.

---

## 3. Data Representation & WasmGC Layout

### 3.1 Four-Tier Adaptive Nodes

Unlike traditional 256-way tries (which waste ~2 KiB per sparse node), `ArtMap` selects the smallest of four inner-node representations based on active fanout:

| Node Variant | Fanout | Key Dispatch Storage | Lookup Cost |
| :--- | :--- | :--- | :--- |
| `ArtNode4` | `1..4` | Sorted `bytes` of length `k <= 4` | Linear scan (<= 4 bytes) |
| `ArtNode16` | `5..16` | Sorted `bytes` of length `k <= 16` | Binary search (<= 4 steps) |
| `ArtNode48` | `17..48` | 256-byte index `bytes` (`0..47`, `255` = empty) | `O(1)` double index |
| `ArtNode256` | `49..256` | Direct 256-slot `(array (Option (ArtNode v)))` | `O(1)` single index |

### 3.2 Wilo Types & WasmGC Layout

```clojure
;; Internal ART node (do not construct or match directly).
(deftype ArtNode [v]
  (ArtEmpty)
  (ArtLeaf bytes v)                                                      ;; full key, value
  (ArtNode4   BytesView (Option v) bytes (array (ArtNode v)))            ;; prefix, exact-val, sorted keys, children
  (ArtNode16  BytesView (Option v) bytes (array (ArtNode v)))            ;; prefix, exact-val, sorted keys, children
  (ArtNode48  BytesView (Option v) bytes (array (ArtNode v)))            ;; prefix, exact-val, 256-byte idx, children
  (ArtNode256 BytesView (Option v) (array (Option (ArtNode v)))))        ;; prefix, exact-val, 256 child slots

(defrecord ArtMap [v]
  [^i64 len
   ^(ArtNode v) root])

(defrecord ArtFrame [v]
  [^(ArtNode v) node
   ^i64 slot])       ;; next child slot index (0..len for Node4/16, byte 0..255 for Node48/256)

(defrecord ArtCursor [v]
  [^(array (ArtFrame v)) stack
   ^(Option (tuple bytes v)) current
   ^(Option BytesView) prefix-bound])
```

- **Zero-copy prefix compression:** Each inner node's `prefix` is a `BytesView` (RFC-54) slicing directly into an existing leaf's immutable `bytes` buffer—no prefix copying on split, and **no maximum prefix length limit** (pessimistic path compression: every inner node stores its exact full compressed prefix, avoiding optimistic leaf re-verification on lookup).
- **Exact prefix-key support (`(Option v)`):** Storing an optional value on every inner node natively supports keys that are exact prefixes of longer keys (including the empty key `bytes-empty`) without reserving `0x00` or appending terminator bytes.
- **WasmGC efficiency:** Packed key tables in `ArtNode4`, `ArtNode16`, and `ArtNode48` use RFC-8 `bytes` (`(array (mut i8))`)—just 1 byte per entry—while `children` arrays use RFC-11 `array-insert` / `array-remove` and RFC-58 `array-builder`.

---

## 4. Core Algorithms & Public API

### 4.1 Core Algorithms
- **Lookup (`art-get`, `art-get-view`):** Tail-recursive descent (`return_call`, zero allocations) tracking current byte depth `d`:
  - `ArtLeaf lk lv` → compare remaining bytes of `lk[d..]` against `key[d..]` via `BytesView`.
  - Inner node → check `prefix` matches `key[d .. d + plen]`; if `d + plen == key-len`, return node's `exact-val`; else dispatch on byte `key[d + plen]` and recurse at `d + plen + 1`.
- **Insert (`art-set`):**
  - **Lazy expansion:** Inserting into `ArtEmpty` creates `ArtLeaf` directly. When descending reaches an `ArtLeaf lk lv` with `lk != key`, compute `lcp = bytes-view-common-prefix-len` from depth `d` and allocate a single `ArtNode4` with `prefix = slice(lk, d, d + lcp)`.
  - **Prefix split:** If an inner node's `prefix` diverges from `key` at offset `p < plen`, create a parent `ArtNode4` with prefix `[0..p)` and re-slice the existing node's prefix to `[p + 1 .. plen)` (zero-copy `BytesView` slice!).
  - **Node growth:** `ArtNode4` (at 4 → 5) promotes to `ArtNode16`; `ArtNode16` (at 16 → 17) builds a 256-byte index via `bytes-builder` and promotes to `ArtNode48`; `ArtNode48` (at 48 → 49) promotes to `ArtNode256` via `array-builder`.
- **Delete (`art-remove`):** Removes child or clears `exact-val`, then applies **canonical contraction**:
  - `ArtNode256` (at 48) → `ArtNode48`; `ArtNode48` (at 16) → `ArtNode16`; `ArtNode16` (at 4) → `ArtNode4`.
  - If an `ArtNode4` has `0` children and `(Some v)` → collapses into `ArtLeaf` (reconstructing or preserving full key).
  - If an `ArtNode4` has `1` child and `(None)` exact-val → merges its prefix + single edge byte into the sole child (if inner node, concatenates prefixes; if `ArtLeaf`, replaces directly with that leaf!).
- **Prefix & range cursors:** `art-cursor-prefix m pfx` walks down to the highest node covering `pfx` in `O(len(pfx))`, then yields all entries in that subtree in unsigned lexicographic byte order (visiting `exact-val` before children `0..255`).

### 4.2 Public API

| Function | Polymorphic Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `art-empty` | `forall v. (fn [] (ArtMap v))` | `O(1)` | Empty `ArtMap` |
| `art-len` | `forall v. (fn [(ArtMap v)] i64)` | `O(1)` | Number of entries |
| `art-empty?` | `forall v. (fn [(ArtMap v)] bool)` | `O(1)` | `true` iff `len == 0` |
| `art-get` | `forall v. (fn [(ArtMap v) bytes] (Option v))` | `O(L)` | Point lookup for `bytes` key |
| `art-get-view` | `forall v. (fn [(ArtMap v) BytesView] (Option v))` | `O(L)` | Zero-copy lookup using `BytesView` |
| `art-contains?` | `forall v. (fn [(ArtMap v) bytes] bool)` | `O(L)` | Membership test |
| `art-set` | `forall v. (fn [(ArtMap v) bytes v] (ArtMap v))` | `O(L)` | Insert or overwrite `key -> val` |
| `art-remove` | `forall v. (fn [(ArtMap v) bytes] (ArtMap v))` | `O(L)` | Remove `key` if present |
| `art-min` / `art-max` | `forall v. (fn [(ArtMap v)] (Option (tuple bytes v)))` | `O(L)` | Lexicographically smallest / largest entry |
| `art-longest-prefix` | `forall v. (fn [(ArtMap v) BytesView] (Option (tuple bytes v)))` | `O(L)` | Longest stored key that is a prefix of input |
| `art-fold` | `forall v a. (fn [(fn [a bytes v] a) a (ArtMap v)] a)` | `O(N)` | Ascending byte-order fold |
| `art-fold-prefix` | `forall v a. (fn [(fn [a bytes v] a) a (ArtMap v) BytesView] a)` | `O(P + R)` | Fold all keys starting with `prefix` |
| `art-cursor-first` | `forall v. (fn [(ArtMap v)] (ArtCursor v))` | `O(L)` | Lexicographic cursor at min key |
| `art-cursor-seek-ge` | `forall v. (fn [(ArtMap v) BytesView] (ArtCursor v))` | `O(L)` | Cursor at first key `>= target` |
| `art-cursor-prefix` | `forall v. (fn [(ArtMap v) BytesView] (ArtCursor v))` | `O(P + L)` | Cursor restricted to keys with prefix |
| `art-cursor-peek` | `forall v. (fn [(ArtCursor v)] (Option (tuple bytes v)))` | `O(1)` | Current `(key, val)` |
| `art-cursor-next` | `forall v. (fn [(ArtCursor v)] (ArtCursor v))` | `O(1)` amort. | Advances to next entry in byte order |
| `art-as-ord-cursor` | `forall v. (fn [(ArtMap v)] (OrdCursor bytes v))` | `O(L)` | Adapts to RFC-59 `(OrdCursor bytes v)` |

*(Where `L` = key length, `P` = prefix length, `N` = total bytes in tree, `R` = entries matching prefix.)*

---

## 5. Complexity & Pure-Functional Invariants

1. **Path compression minimality:** No inner node ever has `0` children and `(None)` exact value, nor `1` child and `(None)` exact value (except transiently before contraction).
2. **Fanout tier invariant:** Active child counts strictly obey `ArtNode4` (`0..4`), `ArtNode16` (`5..16`), `ArtNode48` (`17..48`), and `ArtNode256` (`49..256`).
3. **Byte ordering:** `ArtNode4` and `ArtNode16` key bytes are strictly ascending unsigned (`0..=255`), so iterating slots `0..k-1` directly yields lexicographic byte order; `ArtNode48` and `ArtNode256` iterate byte `0..=255`.
4. **Snapshot isolation:** Updating a key path-copies only nodes along the `<= L` branching points on that key's path; all sibling subtrees are shared unchanged (`O(1)` snapshots).
5. **Memory safety on deletion:** When an `ArtLeaf` whose `bytes` buffer was referenced by an ancestor's `BytesView` prefix is deleted, WasmGC automatically keeps the underlying `$bytes` alive as long as the `BytesView` references it (zero dangling pointers).

---

## 6. Example Usage

```clojure
;; Run with: wilo run std/option.wilo std/bytes_view.wilo std/stream.wilo std/art.wilo examples/art.wilo

(defn main []
  (let [m0 (art-set (art-set (art-empty)
                             (bytes-from-str "users/alice") 1)
                    (bytes-from-str "users/alex") 2)
        ;; Exact prefix key ("users") alongside longer keys
        m1 (art-set m0 (bytes-from-str "users") 0)
        m2 (art-set m1 (bytes-from-str "orders/100") 99)
        pfx (bytes-view-from-bytes (bytes-from-str "users/"))
        user-sum (art-fold-prefix (fn [acc _ v] (+ acc v)) 0 m2 pfx)]
    (assert (= (art-get m0 (bytes-from-str "users")) (None)))
    (assert (= (art-get m1 (bytes-from-str "users")) (Some 0)))
    (assert (= user-sum 3))
    (assert (= (art-cursor-peek (art-cursor-seek-ge m2 (bytes-view-from-bytes (bytes-from-str "users/b"))))
               (None)))
    (println "RFC62_OK")))
```

---

## 7. Testing & Verification Plan

1. **Adaptive tier transitions (`tests/storage_art.rs`):** Insert 256 distinct 1-byte and multi-byte keys sharing a common prefix, verifying exact promotion `Node4 → Node16 → Node48 → Node256` and reverse contraction `Node256 → Node48 → Node16 → Node4 → ArtLeaf → ArtEmpty` on deletion.
2. **Prefix & binary edge cases:** Empty key `bytes-empty`, embedded `0x00` and `0xFF` bytes, chains of nested prefix keys (`"a"`, `"ab"`, `"abc"`, `"abcd"`), and deleting intermediate vs leaf prefix keys.
3. **Differential oracle test:** Run 5,000 random insert/delete/get/seek-ge/prefix-scan operations against RFC-7 `(OrdMap bytes i64)` asserting byte-for-byte identical lookup and iteration results, plus snapshot persistence checks.
4. **Benchmarks:** Add `bench/micro_tests/art_prefixed_keys.wilo` benchmarking 50k long-prefix keys (`tenant/region/table/row`) against `BTreeMap` and `OrdMap`.
