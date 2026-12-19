# RFC-61: High-Fanout Persistent B+Tree Ordered Map (`std/btree.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-6 (`docs/rfcs/rfc-6.md`), RFC-7 (`docs/rfcs/rfc-7.md`), RFC-11 (`docs/rfcs/rfc-11.md`), RFC-58 (`docs/rfcs/rfc-58.md`), RFC-59 (`docs/rfcs/rfc-59.md`)
- **Target:** Pure-Wilo persistent B+Tree (`std/btree.wilo`, branching factor `B = 32`) backed by flat WasmGC arrays with bulk loading, split/join, and zero-materialization seekable cursors

---

## 1. Summary

RFC-7 introduced `(OrdMap k v)` using a 2-way AVL tree. While compact and clean, a binary tree reaches height `20–28` at one million entries, requiring dozens of dependent WasmGC pointer chases per lookup and allocating ~25 struct nodes per mutation.

RFC-61 introduces **`std/btree.wilo`**, a purely functional **Persistent B+Tree Ordered Map** (`(BTreeMap k v)`) with branching factor **`B = 32`**, implemented entirely in pure Wilo on top of flat WasmGC `(array k)`, `(array v)`, and `(array (BTreeNode k v))` using RFC-11's `array-insert` / `array-remove` and RFC-58's freeze-on-exit `array-builder`.

### Goals
- Reduce WasmGC pointer depth by **~5×** compared to RFC-7's AVL `OrdMap` (height `<= 4` for 1M entries, `<= 5` for 32M entries).
- Store keys and values contiguously in flat WasmGC arrays for cache-friendly binary search inside nodes and fast sequential leaf scans.
- Preserve 100% pure immutability, structural sharing, and **free `O(1)` snapshots** for MVCC MemTables and sorted indexes.
- Provide `O(n)` bottom-up bulk loading (`btree-from-sorted`), `O(log₃₂ n)` `btree-split-at` / `btree-join`, and zero-materialization seekable cursors (`btree-cursor-seek-ge`) implementing RFC-59's `(OrdCursor k v)`.
- Support any `k : Ord` and any value type `v` (including `unit`, closures, `bytes`, and nested maps).

### Non-Goals
- Mutable or in-place B+Tree updates (see RFC-64 for freeze-on-exit batch builders and optional RFC-10 uniqueness fast-paths).
- Disk-paged / serialized B+Trees (this is an in-memory WasmGC persistent structure; SSTable block storage belongs to Phase 3).
- Deprecating `std/ordmap.wilo` (`OrdMap` remains useful as a tiny zero-dependency ordered map).

---

## 2. Motivation for Functional KV / LSM / MemTable

A functional LSM `MemTable` (RFC-65) performs three dominant operations:
1. **Point lookups & seeks** (`get-at`, `seek-ge`) during reads: binary searching flat WasmGC arrays inside a 4-level B+Tree avoids the deep pointer-chasing stalls of a 24-level AVL tree.
2. **Range scans & SSTable flushes**: because a **B+Tree** keeps all values strictly in leaf nodes (internal nodes hold only routing separator keys and child references), sequential scans iterate tight `0..len` loops over flat leaf arrays without revisiting internal nodes on every key.
3. **Snapshot-isolated flushes**: rotating an active `MemTable` into an immutable flush queue requires zero copying—retaining the root `(BTreeMap k v)` reference is `O(1)`.

---

## 3. Data Representation & WasmGC Layout

### 3.1 Branching Factor & Constants

| Constant | Value | Meaning |
| :--- | :--- | :--- |
| `BTREE_ORDER` (`B`) | `32` | Maximum children per internal node |
| `BTREE_MAX_KEYS` | `31` | Maximum keys per leaf or internal node (`B - 1`) |
| `BTREE_MIN_KEYS` | `15` | Minimum keys per non-root node (`⌊B / 2⌋ - 1`) |
| `BTREE_MIN_CHILDREN` | `16` | Minimum children per non-root internal node (`B / 2`) |

*(Root is exempt from the minimum occupancy invariant: an empty map has a single empty `BLeaf`, and a non-empty root internal node may have as few as `2` children and `1` separator key.)*

### 3.2 Wilo Types & WasmGC Layout

```clojure
;; Internal B+Tree node (do not construct or match directly).
(deftype BTreeNode [k v]
  (BLeaf (array k) (array v))
  (BInternal (array k) (array (BTreeNode k v))))

(defrecord BTreeMap [k v]
  [^i64 len
   ^i64 height
   ^(BTreeNode k v) root])

;; Explicit persistent cursor stack (zero-materialization range iteration).
(defrecord BTreeFrame [k v]
  [^(BTreeNode k v) node
   ^i64 child-idx])

(defrecord BTreeCursor [k v]
  [^(array (BTreeFrame k v)) path   ;; root-to-parent internal frames (len <= height)
   ^(BTreeNode k v) leaf            ;; current BLeaf
   ^i64 idx                         ;; current entry index in leaf (== leaf-len when exhausted)
   ^(Option k) upper-bound])        ;; optional inclusive upper bound for range cursors
```

- **WasmGC layout:**
  - `BLeaf` lowers to a 2-field struct holding `(ref $arr_k)` and `(ref $arr_v)`. When `k = i64` and `v = i64`, keys and values sit unboxed in compact `(array (mut i64))` blocks (~256 bytes per full leaf). When `v = unit`, `$arr_unit` is a zero-payload length struct.
  - `BInternal` lowers to `(ref $arr_k)` (length `m`) and `(ref $arr_node)` (length `m + 1`). Every key in `children[i]` is `< keys[i]`, and every key in `children[i + 1]` is `>= keys[i]` (standard B+Tree separator invariant).
  - **No sibling `next` pointers:** Because leaves are immutable, storing right-sibling pointers inside `BLeaf` would break persistence (updating the rightmost leaf would cascade copies across every leaf to its left). Instead, `BTreeCursor` carries a tiny immutable `path` array of at most `height` (`<= 5`) frames, advancing across leaf boundaries in amortized `O(1)` time.

---

## 4. Core Algorithms & Public API

### 4.1 Core Operations
- **Intra-node search (`btree--lower-bound`):** Tail-recursive binary search over `(array k)` (at most 5 iterations for `len <= 31`), returning the first index `i` with `keys[i] >= target`.
- **Insert (`btree-set`):** Descends to the target `BLeaf`:
  - Existing key → single `array-set` on `vals` (`O(1)` length unchanged), path-copying `height` internal child arrays via `array-set`.
  - Fresh key with `len < 31` → RFC-11 `array-insert` on `keys` and `vals`.
  - Overflow (`len == 31`) → splits evenly into two leaves of size `16` and `16` via RFC-58 `array-builder` (or `array-slice`), returning `(BInsertSplit left sep_key right)` where `sep_key` is the first key of `right`. Internal splits promote the middle separator key and grow `height` by `1` only when the root splits.
- **Delete (`btree-remove`):** Removes from the target `BLeaf` via `array-remove`. If a non-root node underflows (`< 15` keys), borrows 1 entry from an adjacent sibling (left or right) when that sibling has `> 15` keys, or merges two siblings (`14 + 15 = 29 <= 31`) into one node using `array-concat` / `array-builder`. If the root internal node shrinks to `1` child, collapses the root to that child and decrements `height`.
- **Bulk sorted loading (`btree-from-sorted`):** Given an ascending `(array (tuple k v))` (deduplicating equal keys with last-wins), packs leaves to `~28` keys (leaving ~10% headroom to avoid immediate splits) using RFC-58 `array-builder`, then builds internal levels bottom-up in `O(n)` total time.
- **Split & Join (`btree-split-at`, `btree-join`):** `btree-split-at m pivot` splits `m` into `(tuple left (Option v) right)` in `O(log₃₂ n)` by descending once and joining subtrees along the spine. `btree-join left right` (precondition: `max(left) < min(right)`) splices the shallower tree at the matching height of the taller tree in `O(|h_l - h_r| + 1)`.

### 4.2 Public API

| Function | Polymorphic Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `btree-empty` | `forall k v. (fn [] (BTreeMap k v))` | `O(1)` | Empty `BTreeMap` |
| `btree-len` | `forall k v. (fn [(BTreeMap k v)] i64)` | `O(1)` | Total entry count |
| `btree-empty?` | `forall k v. (fn [(BTreeMap k v)] bool)` | `O(1)` | `true` iff `len == 0` |
| `btree-height` | `forall k v. (fn [(BTreeMap k v)] i64)` | `O(1)` | Tree height (`0` for leaf root) |
| `btree-get` | `forall (k: Ord) v. (fn [(BTreeMap k v) k] (Option v))` | `O(log n)` | Point lookup (zero allocations) |
| `btree-contains?` | `forall (k: Ord) v. (fn [(BTreeMap k v) k] bool)` | `O(log n)` | Membership check |
| `btree-set` | `forall (k: Ord) v. (fn [(BTreeMap k v) k v] (BTreeMap k v))` | `O(log n)` | Insert or overwrite `k -> v` |
| `btree-remove` | `forall (k: Ord) v. (fn [(BTreeMap k v) k] (BTreeMap k v))` | `O(log n)` | Delete `k` if present |
| `btree-min` / `btree-max` | `forall k v. (fn [(BTreeMap k v)] (Option (tuple k v)))` | `O(log₃₂ n)` | Smallest / largest `(k, v)` |
| `btree-from-sorted` | `forall (k: Ord) v. (fn [(array (tuple k v))] (BTreeMap k v))` | `O(n)` | Bottom-up bulk build from sorted pairs |
| `btree-from-array` | `forall (k: Ord) v. (fn [(array (tuple k v))] (BTreeMap k v))` | `O(n log n)` | Builds from arbitrary array (last wins) |
| `btree-split-at` | `forall (k: Ord) v. (fn [(BTreeMap k v) k] (tuple (BTreeMap k v) (Option v) (BTreeMap k v)))` | `O(log n)` | Splits into `< k`, `= k`, `> k` |
| `btree-join` | `forall (k: Ord) v. (fn [(BTreeMap k v) (BTreeMap k v)] (BTreeMap k v))` | `O(log n)` | Joins disjoint maps (`max(l) < min(r)`) |
| `btree-fold` | `forall k v a. (fn [(fn [a k v] a) a (BTreeMap k v)] a)` | `O(n)` | Ascending in-order fold |
| `btree-fold-range` | `forall (k: Ord) v a. (fn [(fn [a k v] a) a (BTreeMap k v) (Option k) (Option k)] a)` | `O(log n + r)` | Inclusive `[lo, hi]` fold |
| `btree-cursor-first` | `forall k v. (fn [(BTreeMap k v)] (BTreeCursor k v))` | `O(log₃₂ n)` | Cursor at minimum entry |
| `btree-cursor-seek-ge` | `forall (k: Ord) v. (fn [(BTreeMap k v) k] (BTreeCursor k v))` | `O(log n)` | Cursor at first key `>= target` |
| `btree-cursor-range` | `forall (k: Ord) v. (fn [(BTreeMap k v) (Option k) (Option k)] (BTreeCursor k v))` | `O(log n)` | Bounded cursor over `[lo, hi]` |
| `btree-cursor-peek` | `forall k v. (fn [(BTreeCursor k v)] (Option (tuple k v)))` | `O(1)` | Current `(k, v)` or `(None)` |
| `btree-cursor-next` | `forall k v. (fn [(BTreeCursor k v)] (BTreeCursor k v))` | `O(1)` amort. | Advances cursor by 1 entry |
| `btree-as-ord-cursor` | `forall (k: Ord) v. (fn [(BTreeMap k v)] (OrdCursor k v))` | `O(log₃₂ n)` | Adapts to RFC-59 `(OrdCursor k v)` |

Also provides a `(btreemap k1 v1 ...)` constructor macro mirroring `ordmap` (RFC-7). All public functions destructure `BTreeMap` and `BTreeCursor` via `match` and prefix internals with `btree--*`.

---

## 5. Complexity & Pure-Functional Invariants

1. **Balanced depth:** Every `BLeaf` resides at exact depth `height`.
2. **Occupancy:** Every non-root `BLeaf` has `15 <= len <= 31` entries; every non-root `BInternal` has `16 <= children <= 32` and `len(keys) == len(children) - 1`.
3. **Strict sorting & separator validity:** Keys in every node are strictly increasing; for every `BInternal`, `max(children[i]) < keys[i] <= min(children[i + 1])`.
4. **Exact length:** `len` equals the exact sum of all `BLeaf` lengths.
5. **Snapshot isolation:** Updating a path allocates at most `height + 1` nodes (`<= 5` at 1M keys); all unvisited subtrees are shared unchanged.
6. **Zero-materialization scans:** `btree-cursor-next` within a leaf allocates only a 4-field `BTreeCursor` record reusing the same `path` and `leaf` references (no intermediate arrays).

---

## 6. Example Usage

```clojure
;; Run with: wilo run std/option.wilo std/stream.wilo std/btree.wilo examples/btree.wilo

(defn main []
  (let [m0 (btree-from-sorted (array (tuple "a" 1) (tuple "b" 2) (tuple "d" 4)))
        m1 (btree-set m0 "c" 3)
        m2 (btree-remove m1 "b")
        c0 (btree-cursor-seek-ge m1 "b")
        c1 (btree-cursor-next c0)]
    ;; Snapshot m0 unaffected by m1/m2
    (assert (= (btree-len m0) 3))
    (assert (= (btree-get m0 "c") (None)))
    (assert (= (btree-get m1 "c") (Some 3)))
    (assert (= (btree-len m2) 3))
    ;; Cursor persistence
    (assert (= (btree-cursor-peek c0) (Some (tuple "b" 2))))
    (assert (= (btree-cursor-peek c1) (Some (tuple "c" 3))))
    (println "RFC61_OK")))
```

---

## 7. Testing & Verification Plan

1. **Structural invariant verifier (`tests/storage_btree.rs`):** White-box validator checking uniform leaf depth, `[15, 31]` occupancy, strict key ordering, separator bounds, and exact `len` after every operation.
2. **Insertion & deletion stress tests:** Ascending, descending, interleaved, and pseudo-random sequences (`n = 0..10_000`) exercising leaf splits, internal splits, root height growth, left/right sibling borrows, sibling merges, and root collapse back to empty.
3. **Bulk load, split, join:** Verify `btree-from-sorted` (including duplicate keys), `btree-split-at` + `btree-join` round-trips, and persistence across historical snapshots.
4. **Cursor & `OrdCursor` tests:** `btree-cursor-first`, `btree-cursor-seek-ge`, `btree-cursor-range` across multi-level leaf boundaries, verifying equivalence against `btree-fold-range` and compatibility with RFC-60 `KMergeCursor`.
5. **Benchmarks:** Add `bench/micro_tests/btree_vs_ordmap.wilo` comparing `BTreeMap` against RFC-7 `OrdMap` for 50k inserts, point lookups, and range scans via `python3 bench/bench.py --smoke`.
