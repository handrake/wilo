# RFC-60: Persistent Priority Queues (`std/heap.wilo`) and Streaming K-Way Merge (`std/kmerge.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-6 (`docs/rfcs/rfc-6.md`), RFC-58 (`docs/rfcs/rfc-58.md`), RFC-59 (`docs/rfcs/rfc-59.md`)
- **Target:** Pure-Wilo persistent leftist min-heap (`std/heap.wilo`) and immutable loser-tree K-way merge cursor (`std/kmerge.wilo`) with deterministic source priority and MVCC version shadowing

---

## 1. Summary

Sorted multi-way merging is the central read and compaction primitive of any LSM-tree storage engine. RFC-60 adds two pure-Wilo standard library modules with **zero compiler changes** and **zero external dependencies**:

1. **`std/heap.wilo`:** A persistent **Leftist Min-Heap** (`(MinHeap k v)`) keyed by any `k : Ord` (plus a comparator-parameterized variant `MinHeapBy` when custom ordering is needed), providing worst-case `O(1)` `heap-peek-min` / `heap-len`, worst-case `O(log n)` `heap-push` / `heap-pop-min` / `heap-meld`, `O(n)` bottom-up construction via `array-builder` (RFC-58), and free `O(1)` snapshots.
2. **`std/kmerge.wilo`:** A pure immutable **Tournament / Loser Tree** (`(KMergeCursor k v)`) that merges `K` seekable `(OrdCursor k v)` streams (RFC-59) in `O(log K)` time per yielded entry with deterministic source-priority tie-breaking and streaming MVCC version shadowing.

### Goals
- Preserve 100% pure immutability and structural sharing: every `MinHeap` and every `KMergeCursor` position is an immutable value supporting free `O(1)` snapshots and rewind/forking.
- Guarantee **worst-case** `O(log n)` heap operations (not merely amortized) so repeated `heap-pop-min` calls against the same historical snapshot never degrade.
- Provide deterministic tie-breaking by source index (`0 < 1 < ... < K - 1`) matching LSM recency order: Active MemTable > Immutable MemTables (newest → oldest) > L0 SSTables (newest → oldest) > L1..Ln SSTables.
- Support streaming MVCC version shadowing and key deduplication without materializing intermediate arrays.
- Follow Wilo `std/` conventions: unique prefixes (`heap-*`, `kmerge-*`), internal `heap--*` / `kmerge--*` helpers, and `match` destructuring to avoid record field ambiguity.

### Non-Goals
- Mutable binary heaps or in-place priority queues (unsuitable for persistent snapshots).
- Parallel/multi-threaded merge workers (WasmGC MVP is single-threaded).
- Disk I/O or SSTable block decoding (handled by later storage RFCs feeding `(OrdCursor k v)` into `KMergeCursor`).

---

## 2. Motivation for Functional KV / LSM / MemTable

In a purely functional LSM engine, a single logical range scan or compaction job must merge keys across many sorted, immutable sources simultaneously:
- The active functional `MemTable`,
- One or more frozen immutable `MemTable`s awaiting flush,
- Multiple overlapping L0 SSTables, and
- Disjoint L1..Ln SSTable level iterators.

A naive pairwise merge takes `O(K)` comparisons per yielded key, while a plain heap-of-cursors re-inserts and pops on every step (`2 log₂ K` comparisons and `O(log K)` heap node allocations per key). A **Loser Tree** stores only the losing source index at each internal node of a complete binary tree of size `K`, requiring exactly `⌈log₂ K⌉` comparisons per advance and performing no heap rebalancing. Meanwhile, `std/heap.wilo` remains essential for dynamic priority queues such as compaction job schedulers, TTL expiration queues, and top-K query executors where the set of items grows and shrinks dynamically.

---

## 3. Data Representation & WasmGC Layout

### 3.1 `std/heap.wilo` — Persistent Leftist Min-Heap

Why a **Leftist Heap** over a Pairing Heap? While pairing heaps are fast in ephemeral workloads, their `O(log n)` `pop-min` bound is amortized; calling `pop-min` repeatedly on the same persistent snapshot can trigger worst-case `O(n)` work on every call. A leftist heap maintains an explicit right-spine rank (`s-value`) so `meld`, `push`, and `pop-min` are **strictly `O(log n)` worst-case**, even under arbitrary persistence.

```clojure
;; Internal leftist tree node (do not construct or match directly).
(deftype HeapNode [k v]
  (HeapEmpty)
  (HeapBranch i64 k v (HeapNode k v) (HeapNode k v))) ;; rank, key, val, left, right

(defrecord MinHeap [k v]
  [^i64 len
   ^(HeapNode k v) root])
```

- **WasmGC layout:** `HeapBranch` compiles to a single unboxed GC struct `(struct (field i64) (field K) (field V) (field (ref $HeapNode)) (field (ref $HeapNode)))`. Zero-sized `unit` values are elided automatically, so `(MinHeap k unit)` acts as a zero-overhead priority set.
- **Leftist invariant:** `(heap--rank (HeapEmpty)) == 0`. For every `(HeapBranch r _ _ l rchild)`, `(>= (heap--rank l) (heap--rank rchild))` and `r == (+ 1 (heap--rank rchild))`. Consequently, the rightmost spine has length `<= ⌊log₂(n + 1)⌋`.

### 3.2 `std/kmerge.wilo` — Pure Immutable Loser Tree

```clojure
(deftype MergeMode
  (MergeKeepAll)              ;; yield every (key, val) in (key ASC, src_id ASC) order
  (MergeFirstPerKey))         ;; yield only the highest-priority (lowest src_id) entry per equal key

(defrecord KMergeCursor [k v]
  [^i64 k-sources                               ;; K >= 0
   ^MergeMode mode                              ;; keep-all vs deduplicate equal keys
   ^i64 winner                                  ;; index in [0, K), or -1 when exhausted
   ^(array i64) losers                          ;; length K (when K > 0): internal loser tree slots
   ^(array (OrdCursor k v)) cursors             ;; length K: current cursor per source
   ^(array (Option (tuple k v))) heads])        ;; length K: cached peek of each source
```

- **WasmGC layout:** All three backing tables are flat WasmGC arrays: `(array (mut i64))` for `losers`, `(array (mut (ref $OrdCursor)))` for `cursors`, and `(array (mut (ref $Option_KV)))` for `heads`. Because `K` in LSM reads is typically `2..32`, each `losers`/`cursors`/`heads` array is a tiny contiguous allocation (16–256 bytes) that WasmGC copies via a single `array.copy` on advance.
- **Loser tree indexing:** For `K` sources, `losers[1..K-1]` store the losing source index of each internal match (with `losers[0]` unused or mirroring `winner`). Source `s` begins at virtual leaf `pos = s + K` and walks upward via `parent = (shr-u pos 1)` until `parent == 0`.
- **Order relation (`kmerge--better?`):** Source `a` beats source `b` iff:
  1. `heads[a]` is `(Some (tuple ka _))` and `heads[b]` is `(None)`, OR
  2. Both are `Some` and `(< ka kb)`, OR
  3. Both are `Some`, `(= ka kb)`, and `(< a b)` (strict deterministic tie-break by source priority).

---

## 4. Public API & Type Signatures

### 4.1 `std/heap.wilo`

| Function | Polymorphic Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `heap-empty` | `forall k v. (fn [] (MinHeap k v))` | `O(1)` | Empty min-heap |
| `heap-len` | `forall k v. (fn [(MinHeap k v)] i64)` | `O(1)` | Number of entries |
| `heap-empty?` | `forall k v. (fn [(MinHeap k v)] bool)` | `O(1)` | `true` iff `len == 0` |
| `heap-peek-min` | `forall k v. (fn [(MinHeap k v)] (Option (tuple k v)))` | `O(1)` | Minimum `(k, v)` without removing |
| `heap-push` | `forall (k: Ord) v. (fn [(MinHeap k v) k v] (MinHeap k v))` | `O(log n)` | Inserts `(k, v)` via singleton meld |
| `heap-pop-min` | `forall (k: Ord) v. (fn [(MinHeap k v)] (Option (tuple (tuple k v) (MinHeap k v))))` | `O(log n)` | Returns `(Some ((k, v), rest))` or `(None)` |
| `heap-meld` | `forall (k: Ord) v. (fn [(MinHeap k v) (MinHeap k v)] (MinHeap k v))` | `O(log(n + m))` | Merges two min-heaps preserving both inputs |
| `heap-from-array` | `forall (k: Ord) v. (fn [(array (tuple k v))] (MinHeap k v))` | `O(n)` | Bottom-up pairwise meld using `array-builder` |
| `heap-to-sorted-stream` | `forall (k: Ord) v. (fn [(MinHeap k v)] (Stream (tuple k v)))` | `O(1)` setup | Lazy sorted extraction stream |

### 4.2 `std/kmerge.wilo`

| Function | Polymorphic Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `kmerge-new` | `forall (k: Ord) v. (fn [(array (OrdCursor k v)) MergeMode] (KMergeCursor k v))` | `O(K log K)` | Builds loser tree over `K` cursors |
| `kmerge-valid?` | `forall k v. (fn [(KMergeCursor k v)] bool)` | `O(1)` | `true` iff `winner >= 0` |
| `kmerge-peek` | `forall k v. (fn [(KMergeCursor k v)] (Option (tuple k v)))` | `O(1)` | Current winning `(k, v)` |
| `kmerge-peek-with-source` | `forall k v. (fn [(KMergeCursor k v)] (Option (tuple i64 k v)))` | `O(1)` | Current `(src_id, k, v)` for diagnostics/compaction |
| `kmerge-next` | `forall (k: Ord) v. (fn [(KMergeCursor k v)] (KMergeCursor k v))` | `O(log K)` | Advances winner (and shadowed equals in `MergeFirstPerKey`) |
| `kmerge-seek-ge` | `forall (k: Ord) v. (fn [(KMergeCursor k v) k] (KMergeCursor k v))` | `O(K (C_seek + log K))` | Seeks all `K` sources to `>= target` and rebuilds tournament |
| `kmerge-shadow-stream` | `forall (k: Ord) (u: Eq) v. (fn [(KMergeCursor k v) (fn [k] u) (fn [k v] bool)] (Stream (tuple k v)))` | `O(1)` setup | Streaming MVCC dedup by extracted user key `u` + predicate filter (e.g., tombstone/seqno visibility) |
| `kmerge-as-ord-cursor` | `forall (k: Ord) v. (fn [(KMergeCursor k v)] (OrdCursor k v))` | `O(1)` | Wraps `KMergeCursor` as a standard RFC-59 `(OrdCursor k v)` |
| `kmerge-to-stream` | `forall (k: Ord) v. (fn [(KMergeCursor k v)] (Stream (tuple k v)))` | `O(1)` | Lazy RFC-59 `(Stream (tuple k v))` over remaining entries |

*Layout & namespace conventions:* Both modules depend on `std/option.wilo`, `std/bitset.wilo` / `array-builder` (RFC-58), and `std/stream.wilo` (RFC-59). All public functions destructure `MinHeap` and `KMergeCursor` via `match` so field names (`len`, `root`, `winner`, `cursors`) never collide with user records.

---

## 5. Complexity & Pure-Functional Invariants

| Operation | Time | WasmGC Allocation | Pure Invariant |
| :--- | :--- | :--- | :--- |
| `heap-peek-min` | `O(1)` | `O(1)` (`Option`) | Zero mutation; returns smallest key |
| `heap-push` / `heap-pop-min` / `heap-meld` | `O(log n)` worst-case | `O(log n)` `HeapBranch` nodes | Shares all untouched left subtrees; `O(1)` snapshots |
| `heap-from-array` | `O(n)` | `O(n)` nodes + `O(n)` builder passes | Pairwise bottom-up merge (`∑ n/2^i = O(n)`) |
| `kmerge-new` | `O(K log K)` | `3` arrays of len `K` via `array-builder` | Source arrays frozen before return |
| `kmerge-next` (`MergeKeepAll`) | `O(log K)` | `O(K)` small array copy + 1 source step | Previous cursor remains valid and unchanged |
| `kmerge-next` (`MergeFirstPerKey`) | `O(d log K)` for `d` shadowed copies | `O(d * K)` small array copies | Emits strictly increasing keys; lowest `src_id` wins |

### Correctness Invariants
1. **Heap-order & rank invariant:** Every `HeapBranch` key is `<=` both children's keys, and `rank(left) >= rank(right)`.
2. **Tournament invariant:** At every step of `KMergeCursor`, `winner` is the unique minimum under `kmerge--better?`, and for every internal node `p`, `losers[p]` holds the loser of the match between the winners of `p`'s left and right subtrees.
3. **MVCC shadowing stability:** In `MergeFirstPerKey` and `kmerge-shadow-stream`, when multiple sources contain the same logical key, the entry from the smallest `src_id` (newest layer) is emitted and all strictly higher `src_id` entries for that key are skipped without violating ascending output order.
4. **Tail recursion:** `kmerge--replay` and `heap--pop-stream` use tail-recursive loops compiling to Wasm `return_call`.

---

## 6. Example Usage

```clojure
;; Run with: wilo run std/option.wilo std/stream.wilo std/heap.wilo std/kmerge.wilo examples/kmerge.wilo

(defn main []
  ;; 1. Persistent MinHeap with O(1) snapshot
  (let [h0 (heap-from-array (array (tuple 30 "c") (tuple 10 "a") (tuple 20 "b")))
        h1 (heap-push h0 5 "z")]
    (assert (= (option-map (fn [p] (get p 0)) (heap-peek-min h0)) (Some 10)))
    (assert (= (option-map (fn [p] (get p 0)) (heap-peek-min h1)) (Some 5))))

  ;; 2. K-Way Merge across Active MemTable (src 0) and L0 SSTable (src 1)
  (let [mem-cur (ord-cursor-from-array (array (tuple "k1" "new-1") (tuple "k3" "new-3")))
        sst-cur (ord-cursor-from-array (array (tuple "k1" "old-1") (tuple "k2" "old-2")))
        km0 (kmerge-new (array mem-cur sst-cur) (MergeFirstPerKey))
        ;; Seek directly to "k2" without touching earlier snapshot km0
        km-seek (kmerge-seek-ge km0 "k2")]
    ;; Snapshot km0 still starts at "k1" -> "new-1" (src 0 shadows src 1)
    (assert (= (kmerge-peek km0) (Some (tuple "k1" "new-1"))))
    (assert (= (kmerge-peek km-seek) (Some (tuple "k2" "old-2"))))
    (assert (= (kmerge-peek (kmerge-next km-seek)) (Some (tuple "k3" "new-3"))))
    (println "RFC60_OK")))
```

---

## 7. Testing & Verification Plan

1. **Leftist heap invariants (`tests/storage_heap.rs`):**
   - Empty heap, singleton push/pop, duplicate keys, `heap-meld` of disjoint and overlapping heaps, `heap-from-array` on `n = 0..2000` pseudo-random inputs asserting sorted extraction and leftist rank invariant at every node.
   - Persistence test: retain `h0` while performing 500 pushes/pops on derived heaps, verifying `h0` yields identical sorted output.
   - Polymorphism: `i64`, `str`, `bytes` keys; `unit` and closure values.
2. **Loser-tree K-way merge (`tests/storage_kmerge.rs`):**
   - `K = 0, 1, 2, 3, 7, 8, 16, 33` (covering power-of-two and non-power-of-two fanouts) with empty sources interspersed.
   - Deterministic tie-breaking across `K = 8` sources containing identical keys, asserting `MergeKeepAll` emits `src 0..7` in exact order and `MergeFirstPerKey` emits only `src 0`.
   - `kmerge-seek-ge` to before-min, exact hit, between-keys, and past-max, plus verifying earlier cursor snapshots remain untouched.
   - `kmerge-shadow-stream` simulating MVCC `(user_key, seqno)` entries with tombstones across 4 layers.
3. **Benchmarks:** Add `bench/micro_tests/kmerge_16way.wilo` measuring 16-way merge throughput over 100k keys via `python3 bench/bench.py --smoke`.
