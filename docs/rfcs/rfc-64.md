# RFC-64: Freeze-on-Exit Transient Tree Builders and Uniqueness-Backed Batch Updates (`std/btree_builder.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-8 (`docs/rfcs/rfc-8.md`), RFC-10 (`docs/rfcs/rfc-10.md`), RFC-58 (`docs/rfcs/rfc-58.md`), RFC-61 (`docs/rfcs/rfc-61.md`)
- **Target:** Pure-Wilo freeze-on-exit batch B+Tree builder (`std/btree_builder.wilo`) with structural subtree sharing and an optional RFC-10 uniqueness fast-path

---

## 1. Summary

Applying a batch of `M` mutations sequentially to a persistent `(BTreeMap k v)` (RFC-61) via `M` calls to `btree-set` / `btree-remove` allocates up to `O(M * h)` tree nodes—even when dozens of keys fall into the exact same leaf and ancestor path. In an LSM `MemTable` ingesting `WriteBatch`es (RFC-65) or loading initial checkpoints, per-key path copying amplifies WasmGC allocation pressure unnecessarily.

RFC-64 introduces **`std/btree_builder.wilo`**, solving batch write amplification while preserving **100% pure value semantics at the API boundary**:

1. **Freeze-on-exit batch builders & single-pass sorted tree merge (zero compiler changes beyond RFC-58):**
   - `btree-apply-sorted-batch`: merges an existing immutable `(BTreeMap k v)` with a sorted batch of puts/deletes in a single recursive pass, **sharing every untouched subtree verbatim** and allocating every modified leaf and ancestor node **at most once per batch** using RFC-58's freeze-on-exit `array-builder`.
   - `(BTreeBuilder k v)`: a freeze-on-exit accumulator that stages unsorted puts/deletes in an RFC-58 `array-builder`, sorts and deduplicates (last-write-wins) on exit, and atomically freezes into an immutable `(BTreeMap k v)` (either from scratch or overlaid onto a base `BTreeMap`).
2. **Optional RFC-10 `(uniq ...)` fast-path (benchmark-gated):**
   - When RFC-10 uniqueness types are enabled, internal batch/build passes can construct and rebalance uniquely owned `(uniq (array k))` / `(uniq (array v))` node arrays in place via `array-set!` and zero-copy coerce them to shared `(array k)` / `(array v)` on freeze, eliminating even the transient `array-builder` copy when `len < cap`.

### Goals
- Eliminate redundant per-key path copying during batch updates: applying `M` mutations touching `T` leaves allocates `O(T * h)` nodes instead of `O(M * h)`.
- Guarantee **100% structural sharing** of every subtree whose key range contains no batch entries (base `BTreeMap` snapshots remain completely untouched).
- Enforce strict freeze-on-exit safety: once `btree-builder-freeze` / `btree-builder-apply` finishes, any subsequent write to the builder traps immediately (inheriting RFC-8 / RFC-58 frozen-flag semantics).
- Work out of the box with **only RFC-58** (`array-builder`), with RFC-10 uniqueness acceleration cleanly isolated behind internal helpers.

### Non-Goals
- Exposing mutable `BTreeNode` handles or Clojure-style persistent/transient aliasing outside the builder scope.
- Adding a runtime reference counter to WasmGC structs.
- Concurrent/parallel batch application (WasmGC MVP is single-threaded).

---

## 2. Motivation for Functional KV / LSM / MemTable

Consider an LSM `MemTable` holding 256,000 keys (`height = 3`, `B = 32`) receiving a `WriteBatch` of `M = 1,000` keys:
- **Sequential `btree-set`:** Copies ~`4,000` nodes (each allocating 2 WasmGC arrays = `8,000` arrays), copying the root node **1,000 times**.
- **RFC-64 `btree-apply-sorted-batch`:** Copies the root node **exactly once**, copies each touched internal node **at most once**, merges each touched leaf in a single linear pass, and shares >95% of untouched leaves directly by reference. For clustered or sequential keys (common in time-series and auto-increment writes), allocation drops by **10×–30×** while keeping the prior `MemTable` snapshot 100% immutable!

---

## 3. Data Representation & WasmGC Layout

```clojure
;; Batch mutation operation for a single key.
(deftype BatchOp [v]
  (BatchPut v)
  (BatchDelete))

;; Staged entry inside a freeze-on-exit builder (seq preserves last-write-wins order).
(defrecord BatchEntry [k v]
  [^k key
   ^i64 order
   ^(BatchOp v) op])

;; Freeze-on-exit B+Tree builder wrapping RFC-58 polymorphic array-builder.
(defrecord BTreeBuilder [k v]
  [^(Option (BTreeMap k v)) base                    ;; None = build fresh, Some = overlay onto base
   ^(array-builder (BatchEntry k v)) staged])       ;; enforces freeze-on-exit via RFC-58 frozen flag

;; Internal result of merging a sorted batch slice into a BTreeNode.
(deftype MergeRes [k v]
  (MergeUnchanged (BTreeNode k v))                           ;; zero allocations: exact original subtree
  (MergeReplaced (BTreeNode k v) i64)                        ;; 1 node + delta len (may underflow if < MIN)
  (MergeSplit (array k) (array (BTreeNode k v)) i64))        ;; >= 2 balanced nodes + separator keys + delta len
```

- **WasmGC layout & zero extra runtime flags:** Because `BTreeBuilder` delegates staging to RFC-58's `(array-builder (BatchEntry k v))`, freezing `staged` via `array-builder-freeze` sets the builder's internal `$frozen = 1` flag automatically—any subsequent `btree-builder-put`, `btree-builder-delete`, or second `btree-builder-freeze` traps immediately with zero extra state fields.
- **Unchanged subtree fast-path:** `MergeUnchanged` returns the exact `(ref $BTreeNode)` from the base `BTreeMap`. If every child of an internal node returns `MergeUnchanged` (e.g., deleting missing keys only), the parent also returns `MergeUnchanged` without allocating a single new node.

---

## 4. Core Algorithms & Public API

### 4.1 Single-Pass Sorted Tree Merge (`btree-apply-sorted-batch`)

Given a base `(BTreeMap k v)` and a strictly ascending, deduplicated `(array (tuple k (BatchOp v)))` slice `[lo, hi)`:
1. **Empty slice (`lo == hi`):** Return `(MergeUnchanged node)` immediately in `O(1)`.
2. **`BLeaf keys vals`:** Perform a single two-pointer linear merge of `(keys, vals)` with `batch[lo..hi)` into RFC-58 `array-builder`s `out_k` and `out_v`:
   - `leaf_k < batch_k` → copy existing `(leaf_k, leaf_v)`.
   - `leaf_k == batch_k` → if `BatchPut v`, emit `(batch_k, v)` (`delta += 0`); if `BatchDelete`, skip (`delta -= 1`).
   - `leaf_k > batch_k` → if `BatchPut v`, emit `(batch_k, v)` (`delta += 1`); if `BatchDelete`, no-op.
   - If the merged output has `<= 31` entries, freeze directly into a single `BLeaf`.
   - If `> 31` entries, partition evenly into `⌈total / 28⌉` balanced `BLeaf`s (each `15..31` entries) and return `MergeSplit`.
3. **`BInternal sep_keys children`:** Partition `[lo, hi)` across the `m + 1` child ranges using binary search (`btree-builder--partition-batch`) on each separator key `sep_keys[i]`:
   - For any child `c` whose sub-slice `[c_lo, c_hi)` is empty, keep `children[c]` untouched without recursing!
   - Recursively merge only non-empty sub-slices.
   - Recombine resulting child sequences in a single left-to-right pass into `array-builder`s, resolving any underflowing child (`< 15` keys) by borrowing from or merging with its adjacent sibling, and splitting the rebuilt internal node into `MergeSplit` if it exceeds `32` children.
4. **Root normalization:** If the root returns `MergeSplit`, build new parent internal level(s) upward (incrementing `height`); if the root internal node collapses to `1` child, unwrap to that child (decrementing `height`).

### 4.2 Freeze-on-Exit Unsorted Builder (`BTreeBuilder`)
- `btree-builder-put` / `btree-builder-delete` push a `(BatchEntry k seq op)` into `staged` in `O(1)` amortized time.
- `btree-builder-freeze` freezes `staged` into an immutable array, sorts by `(key ASC, order ASC)` via bottom-up merge sort (using `array-builder` scratch buffers), collapses duplicate keys keeping the highest `order` (last-write-wins), and delegates to either `btree-from-sorted` (when `base` is `None`) or `btree-apply-sorted-batch` (when `base` is `Some`).

### 4.3 Optional RFC-10 Uniqueness Fast-Path
If RFC-10 is adopted, internal leaf-packing and merge-sort routines (`btree-builder--sort-uniq`, `btree-builder--pack-leaf-uniq`) may swap `(array-builder a)` for `(uniq (array a))` with `array-set!`, freezing via zero-cost `(as (array a) u)`. The public `std/btree_builder.wilo` API and pure-functional guarantees remain **100% identical**.

### 4.4 Public API

| Function | Polymorphic Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `btree-builder-new` | `forall k v. (fn [] (BTreeBuilder k v))` | `O(1)` | Fresh builder starting from empty map |
| `btree-builder-with-capacity` | `forall k v. (fn [i64] (BTreeBuilder k v))` | `O(1)` | Preallocated builder for `cap` ops |
| `btree-builder-from` | `forall k v. (fn [(BTreeMap k v)] (BTreeBuilder k v))` | `O(1)` | Overlay builder on an existing immutable `BTreeMap` |
| `btree-builder-len` | `forall k v. (fn [(BTreeBuilder k v)] i64)` | `O(1)` | Number of staged ops (traps if frozen) |
| `btree-builder-put` | `forall k v. (fn [(BTreeBuilder k v) k v] unit)` | `O(1)` amort. | Stages `k -> v` (traps if frozen) |
| `btree-builder-delete` | `forall k v. (fn [(BTreeBuilder k v) k] unit)` | `O(1)` amort. | Stages deletion of `k` (traps if frozen) |
| `btree-builder-freeze` | `forall (k: Ord) v. (fn [(BTreeBuilder k v)] (BTreeMap k v))` | `O(M log M + T log n)` | Freezes builder and returns immutable `BTreeMap` |
| `btree-apply-sorted-batch` | `forall (k: Ord) v. (fn [(BTreeMap k v) (array (tuple k (BatchOp v)))] (BTreeMap k v))` | `O(M + T log n)` | Pure single-pass merge of pre-sorted batch into `BTreeMap` |

*(Where `M` = batch size, `T` = number of distinct leaves touched, `n` = base map size.)*

*Layout & namespace conventions:* `std/btree_builder.wilo` is loaded after `std/option.wilo`, `std/stream.wilo`, and `std/btree.wilo`. Internal helpers use `btree-builder--*` (`MergeRes`, `BatchEntry`, and split/rebalance helpers are internal). All public functions destructure `BTreeBuilder` and `BTreeMap` via `match` rather than unqualified field access to avoid record field ambiguity with user types.

---

## 5. Complexity & Pure-Functional Invariants

1. **Pure equivalence law:** For every base map `m` and sequence of puts/deletes `ops`, freezing a `BTreeBuilder` from `m` with `ops` yields a `BTreeMap` whose key-value mapping is **extensionally identical** to folding `btree-set` / `btree-remove` over `ops` left-to-right, while preserving all RFC-61 B+Tree occupancy, balance, and length invariants.
2. **Single-allocation bound:** In `btree-apply-sorted-batch`, every touched leaf and internal node is allocated **at most once** per batch; untouched subtrees incur **0** allocations.
3. **No observable mutation:** Base `BTreeMap` `m` is never mutated; frozen `BTreeBuilder` traps on any post-freeze call (including double-freeze); returned `BTreeMap` is strictly immutable.

---

## 6. Example Usage

```clojure
;; Run with: wilo run std/option.wilo std/stream.wilo std/btree.wilo std/btree_builder.wilo examples/btree_builder.wilo

(defn main []
  (let [base (btree-from-sorted (array (tuple "a" 1) (tuple "b" 2) (tuple "e" 5)))
        b (btree-builder-from base)]
    (btree-builder-put b "c" 3)
    (btree-builder-put b "b" 20)     ;; overwrites "b"
    (btree-builder-put b "b" 200)    ;; last-write-wins inside same batch
    (btree-builder-delete b "e")
    (let [next (btree-builder-freeze b)]
      ;; Base snapshot is completely untouched
      (assert (= (btree-get base "b") (Some 2)))
      (assert (= (btree-get base "e") (Some 5)))
      ;; New map reflects atomic batch
      (assert (= (btree-get next "b") (Some 200)))
      (assert (= (btree-get next "c") (Some 3)))
      (assert (= (btree-get next "e") (None)))
      (assert (= (btree-len next) 3))
      (println "RFC64_OK"))))
```

---

## 7. Testing & Verification Plan

1. **Equivalence & invariant fuzzing (`tests/storage_btree_builder.rs`):**
   - Generate 500 random batches (sizes `0..2000`, mixing inserts, overwrites, duplicate intra-batch keys, present deletes, and missing deletes) applied to base `BTreeMap`s of sizes `0..10_000`.
   - Assert every resulting `BTreeMap` passes RFC-61's full B+Tree structural validator and matches sequential `btree-set` / `btree-remove` entry-for-entry.
   - Assert base snapshots before each batch remain bitwise identical after freezing.
2. **Boundary cases:** Deleting 100% of keys in a multi-level tree (collapsing cleanly to empty), inserting 5,000 contiguous keys into a single leaf gap (multi-way leaf + internal split), and applying a no-op batch of missing deletes (verifying zero node replacement).
3. **Freeze-on-exit trap tests:** Verify `wasmtime` traps on `btree-builder-put`, `btree-builder-delete`, `btree-builder-len`, and second `btree-builder-freeze` after freeze.
4. **Benchmarks:** Add `bench/micro_tests/btree_batch_update.wilo` comparing `btree-apply-sorted-batch` vs sequential `btree-set` for 100-key and 2,000-key batches on a 100k-key `BTreeMap`.
