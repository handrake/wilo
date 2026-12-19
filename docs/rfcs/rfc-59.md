# RFC-59: Pure Pull-Based Lazy Streams and Seekable Ordered Cursors (`std/stream.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-2 (`docs/rfcs/rfc-2.md`), RFC-6 (`docs/rfcs/rfc-6.md`), RFC-7 (`docs/rfcs/rfc-7.md`), RFC-54 (`docs/rfcs/rfc-54.md`)
- **Target:** Pure-Wilo `std/stream.wilo` (zero compiler changes)

---

## 1. Summary

Storage engines process datasets that far exceed available memory—range scans over millions of keys, WAL replay at startup, and k-way merge compaction across a MemTable plus multiple L0–Ln SSTables. Materializing intermediate `(array (tuple k v))` collections breaks streaming latency and causes GC spikes, while naive recursive closure pipelines blow the Wasm call stack on heavily filtered streams.

RFC-59 specifies `std/stream.wilo`, a pure-Wilo standard library module with **zero compiler changes**, providing two composable pull-based abstractions designed specifically for Wilo's WasmGC + `tail-call` execution model:

1. **`(Stream a)`:** A purely functional, pull-based lazy stream with `O(1)` working memory per stage, tail-call-safe combinators (`stream-map`, `stream-filter`, `stream-take`, `stream-drop`, `stream-fold`, `stream-try-fold`, `stream-merge-sorted`), and zero stack growth even when millions of items are skipped or folded.
2. **`(OrdCursor k v)`:** A purely immutable, **seekable** ordered key-value cursor supporting `peek`, `next`, `seek-ge` (lower bound), and `seek-le` (predecessor seek), along with lazy range slicing, value mapping, filtering, and 2-way / k-way sorted merging (`ord-cursor-merge`, `ord-cursor-merge-many`) parameterized by a comparator `(fn [k k] i32)` (supporting `BytesView` via `bytes-view-cmp` as well as any `Ord` key).

### Goals
- Strictly pull-based, purely immutable iteration: advancing or seeking returns a new `Stream` / `OrdCursor` without mutating prior snapshots.
- **Stack-safety via `tail-call` (`return_call` / `return_call_ref`):** Every skipping combinator (`stream-filter`, `stream-drop`, `ord-cursor-filter`) and consumer (`stream-fold`, `stream-try-fold`, `ord-cursor-fold`) executes its loop in strict tail position—zero stack growth across arbitrarily many elements.
- First-class seekable merging (`seek-ge` on a merged LSM cursor delegates `seek-ge` directly to every underlying MemTable/SSTable cursor in `O(log n)` rather than linearly scanning).
- Seamless fallible streaming via `(Stream (Result a e))` + short-circuiting `stream-try-fold` (no separate fallible stream type required).

### Non-Goals
- Push-based / reactive streams, async/await futures, or concurrent backpressure channels (Wilo targets single-threaded WasmGC).
- Automatic resource cleanup / RAII `Drop` handles (explicitly closing file descriptors belongs to the WASI I/O layer).
- Reaching into `std/ordmap.wilo`'s private `OrdNode` internals from `std/stream.wilo`; `OrdMap` cursor construction is exposed via a thin adapter or `ordmap-cursor` helper without breaking RFC-7 encapsulation.

---

## 2. Motivation for Functional KV, WAL Replay, and LSM Compaction

- **LSM-tree range scans (`scan(lo, hi)`):** A single query merges a live persistent `OrdMap` MemTable, frozen immutable MemTables, and sorted SSTable block iterators. Wrapping each source as an `(OrdCursor BytesView BytesView)` allows `ord-cursor-merge-many` to present one unified, sorted, snapshot-isolated view where `seek-ge lo` jumps straight to the target SSTable block via binary search.
- **Compaction & MVCC garbage collection:** Compaction streams `(user_key ASC, seqno DESC)` entries through `ord-cursor-merge-many` → `stream-filter` (dropping shadowed versions older than the oldest active snapshot) → SSTable block builder, holding only **one active element per input SSTable** in WasmGC memory.
- **WAL replay:** Replaying a multi-megabyte write-ahead log as a `(Stream (Result WalRecord DecodeError))` consumed by `stream-try-fold` decodes one frame at a time with `O(1)` working memory and stops cleanly at the first corrupt/truncated tail record.

---

## 3. Data Representation & WasmGC Tail-Call Design

### 3.1 Pull-Based `(Stream a)`

In Wilo's Rank-1 HM type system, nominal recursion is expressed through `deftype` and `defrecord` (lowered into RFC-2's unified WasmGC `rec` group):

```clojure
(deftype StreamStep [a]
  (StreamDone)
  (StreamYield a (Stream a)))

(defrecord Stream [a]
  [^(fn [] (StreamStep a)) next-fn])
```

**Why this avoids stack-overflowing closure chains:**
- A consumer calling `(stream-fold f acc s)` invokes `(stream-next s)` in a tail-recursive loop.
- Crucially, inside `stream-filter pred s`, the step closure does **not** return a skipped marker or recurse non-tail-recursively; it runs a local tail-recursive helper:
  ```clojure
  (defn stream--filter-step [pred s]
    (match (stream-next s)
      [(StreamDone) (StreamDone)]
      [(StreamYield x rest)
       (if (pred x)
         (StreamYield x (stream-filter pred rest))
         (stream--filter-step pred rest))]))
  ```
  Here `(stream--filter-step pred rest)` is in **strict tail position** (`return_call`), so skipping 1,000,000 non-matching records uses **O(1) Wasm stack space**!
- Similarly, `stream-concat` avoids O(depth) nesting on left-associated concatenations by representing `stream-concat-all` over a list/array of remaining streams (`stream--concat-step` pops exhausted streams in tail position).

### 3.2 Seekable Ordered Cursor `(OrdCursor k v)`

Because Wilo has no trait/vtable syntax, an `(OrdCursor k v)` is an explicit, purely immutable record of four closures (dictionary-passing style, unboxed on WasmGC as a single 4-field struct):

```clojure
(deftype CursorStep [k v]
  (CursorDone)
  (CursorItem k v (OrdCursor k v)))

(defrecord OrdCursor [k v]
  [^(fn [] (Option (tuple k v))) peek-fn
   ^(fn [] (CursorStep k v))     next-fn
   ^(fn [k] (OrdCursor k v))     seek-ge-fn
   ^(fn [k] (OrdCursor k v))     seek-le-fn])
```

**Semantics of the four operations:**
- `peek`: Returns `(Some (tuple k v))` for the cursor's current entry without advancing, or `(None)` if exhausted. Calling `peek` twice returns the exact same entry (pure, O(1)).
- `next`: Returns `(CursorItem k v next-cursor)` where `next-cursor` is positioned at the strictly following entry, or `(CursorDone)` if exhausted.
- `seek-ge target`: Returns a new `OrdCursor` positioned at the **first** entry with `key >= target` (under the cursor's comparator), or an exhausted cursor if all keys are `< target`.
- `seek-le target`: Returns a new `OrdCursor` positioned at the **last** entry with `key <= target`, or an exhausted cursor if all keys are `> target`.

**Sorted Merge Semantics (`ord-cursor-merge` & `ord-cursor-merge-many`):**
- Parameterized by `cmp : (fn [k k] i32)` (`< 0`, `= 0`, `> 0`) and a duplicate-key policy:
  ```clojure
  (deftype MergeDupPolicy
    (KeepAll)        ;; emit both left then right (e.g., distinct MVCC versions)
    (PreferLeft))    ;; keep left entry and drop right entry with equal key (L0 shadows L1)
  ```
- `ord-cursor-merge` compares `(ord-cursor-peek left)` and `(ord-cursor-peek right)` in `O(1)` (with `O(key)` comparator cost), emitting the smaller key.
- `ord-cursor-merge-many` organizes `k` cursors into a balanced binary merge tree of depth `ceil(log₂ k)` so each `next` takes `O(log k)` comparisons and `seek-ge target` propagates `seek-ge` to every leaf cursor.

---

## 4. Public API & Type Signatures (`std/stream.wilo`)

Dependencies: `std/option.wilo`, `std/result.wilo`, `std/bytes_view.wilo`. Public functions destructure records via `match`; internal helpers use `stream--*` and `ord-cursor--*`.

### 4.1 Comparator Helpers & `(Stream a)` API

| Function | Polymorphic Type | Time (per step) | Semantics |
| :--- | :--- | :--- | :--- |
| `stream-cmp-ord` | `forall (k: Ord). (fn [k k] i32)` | `O(cmp)` | Three-way comparator (`-1i32`, `0i32`, `1i32`) for any `Ord` type |
| `stream-empty` | `forall a. (fn [] (Stream a))` | `O(1)` | Empty stream yielding `(StreamDone)` |
| `stream-singleton` | `forall a. (fn [a] (Stream a))` | `O(1)` | Single-element stream |
| `stream-unfold` | `forall s a. (fn [(fn [s] (Option (tuple a s))) s] (Stream a))` | `O(step)` | Builds a lazy stream from seed state `s` |
| `stream-range` | `(fn [i64 i64] (Stream i64))` | `O(1)` | Half-open integer stream `[start, end)` |
| `stream-from-array` | `forall a. (fn [(array a)] (Stream a))` | `O(1)` | Index-backed lazy stream over an immutable array |
| `stream-next` | `forall a. (fn [(Stream a)] (StreamStep a))` | `O(step)` | Pulls one step (`StreamDone` or `StreamYield`) |
| `stream-map` | `forall a b. (fn [(fn [a] b) (Stream a)] (Stream b))` | `O(1)` | Lazily transforms each yielded item |
| `stream-filter` | `forall a. (fn [(fn [a] bool) (Stream a)] (Stream a))` | `O(skipped)` | Tail-call-safe lazy filtering |
| `stream-filter-map` | `forall a b. (fn [(fn [a] (Option b)) (Stream a)] (Stream b))` | `O(skipped)` | Fused tail-call-safe map + filter |
| `stream-take` | `forall a. (fn [i64 (Stream a)] (Stream a))` | `O(1)` | Yields at most `n` items |
| `stream-drop` | `forall a. (fn [i64 (Stream a)] (Stream a))` | `O(n)` first step | Tail-recursively skips up to `n` items |
| `stream-take-while` | `forall a. (fn [(fn [a] bool) (Stream a)] (Stream a))` | `O(1)` | Stops immediately on first item failing `pred` |
| `stream-concat` | `forall a. (fn [(Stream a) (Stream a)] (Stream a))` | `O(1)` | Appends second stream after first completes |
| `stream-zip` | `forall a b. (fn [(Stream a) (Stream b)] (Stream (tuple a b)))` | `O(1)` | Pairs items until either stream ends |
| `stream-merge-sorted` | `forall a. (fn [(fn [a a] i32) (Stream a) (Stream a)] (Stream a))` | `O(1)` | Lazy 2-way sorted merge (left first on ties) |
| `stream-fold` | `forall a b. (fn [(fn [b a] b) b (Stream a)] b)` | `O(n)` total | Tail-recursive eager fold over all items |
| `stream-try-fold` | `forall a b e. (fn [(fn [b a] (Result b e)) b (Stream (Result a e))] (Result b e))` | `O(n)` total | Tail-recursive short-circuiting fold for fallible streams |
| `stream-to-array` | `forall a. (fn [(Stream a)] (array a))` | `O(n)` total | Collects stream into an array (uses RFC-58 `array-builder` once available, or divide-and-conquer) |

### 4.2 Seekable `(OrdCursor k v)` API

| Function | Polymorphic Type | Semantics |
| :--- | :--- | :--- |
| `ord-cursor-empty` | `forall k v. (fn [] (OrdCursor k v))` | Exhausted cursor (`peek = None`, `seek-*` returns empty) |
| `ord-cursor-from-array` | `forall k v. (fn [(fn [k k] i32) (array (tuple k v))] (OrdCursor k v))` | Binary-search seekable cursor (`O(log n)` `seek-ge` / `seek-le`, `O(1)` `peek` / `next`) |
| `ord-cursor-peek` | `forall k v. (fn [(OrdCursor k v)] (Option (tuple k v)))` | Inspects current `(k, v)` without advancing |
| `ord-cursor-next` | `forall k v. (fn [(OrdCursor k v)] (CursorStep k v))` | Yields current `(k, v)` and next cursor |
| `ord-cursor-seek-ge` | `forall k v. (fn [(OrdCursor k v) k] (OrdCursor k v))` | Positions at first entry with `key >= target` |
| `ord-cursor-seek-le` | `forall k v. (fn [(OrdCursor k v) k] (OrdCursor k v))` | Positions at last entry with `key <= target` |
| `ord-cursor-map-values` | `forall k v w. (fn [(fn [k v] w) (OrdCursor k v)] (OrdCursor k w))` | Lazily maps values while preserving seekability |
| `ord-cursor-filter` | `forall k v. (fn [(fn [k v] bool) (OrdCursor k v)] (OrdCursor k v))` | Tail-call-safe filtered cursor (e.g., skipping tombstones or future MVCC seqnos) |
| `ord-cursor-range` | `forall k v. (fn [(fn [k k] i32) (Option k) (Option k) (OrdCursor k v)] (OrdCursor k v))` | Inclusive `[lo, hi]` slice (seeks to `lo` upfront, stops when `key > hi`) |
| `ord-cursor-merge` | `forall k v. (fn [(fn [k k] i32) MergeDupPolicy (OrdCursor k v) (OrdCursor k v)] (OrdCursor k v))` | 2-way seekable sorted merge |
| `ord-cursor-merge-many` | `forall k v. (fn [(fn [k k] i32) MergeDupPolicy (array (OrdCursor k v))] (OrdCursor k v))` | Balanced `O(log k)` k-way seekable sorted merge |
| `ord-cursor-to-stream` | `forall k v. (fn [(OrdCursor k v)] (Stream (tuple k v)))` | Converts a cursor from its current position into a `(Stream (tuple k v))` |
| `ord-cursor-fold` | `forall k v a. (fn [(fn [a k v] a) a (OrdCursor k v)] a)` | Tail-recursive eager fold over remaining cursor entries |

---

## 5. Complexity & Pure-Functional Invariants

1. **Snapshot immutability:** Calling `ord-cursor-next`, `ord-cursor-seek-ge`, or `stream-next` never mutates the input cursor or stream. Holding an earlier cursor lets callers re-scan or branch from any checkpoint freely.
2. **O(1) stack depth:** `stream-fold`, `stream-try-fold`, `stream-filter`, `stream-drop`, `ord-cursor-filter`, and `ord-cursor-fold` are all tail-recursive (`return_call` / `return_call_ref`), verified to run over 1,000,000+ elements without exhausting Wasm's call stack.
3. **O(1) working memory per stream:** Pull-based evaluation produces one element at a time; a k-way merge of `k` sorted cursors retains at most `O(k)` cursor states in memory regardless of total dataset size.
4. **Monotonicity invariant:** Given sorted input cursors under `cmp`, `ord-cursor-merge` and `ord-cursor-merge-many` always yield keys in non-decreasing order (strictly increasing under `PreferLeft`).

---

## 6. Example Usage: Seekable Multi-Source LSM Range Scan

```clojure
;; Run with: wilo run std/option.wilo std/result.wilo std/bytes_view.wilo std/stream.wilo app.wilo

(defn main []
  (let [l0 (ord-cursor-from-array stream-cmp-ord
             (array (tuple "b" 20) (tuple "d" 40)))
        l1 (ord-cursor-from-array stream-cmp-ord
             (array (tuple "a" 1) (tuple "b" 2) (tuple "c" 3) (tuple "e" 5)))
        ;; L0 shadows L1 on duplicate key "b"
        merged (ord-cursor-merge stream-cmp-ord (PreferLeft) l0 l1)
        ;; Seek directly to >= "b" and bound to <= "d"
        sliced (ord-cursor-range stream-cmp-ord (Some "b") (Some "d") merged)
        total  (ord-cursor-fold (fn [acc _ v] (+ acc v)) 0 sliced)]
    ;; Expects "b":20 + "c":3 + "d":40 = 63 (not "b":2!)
    (assert (= total 63))
    ;; Original `merged` snapshot is untouched and still starts at "a":1
    (match (ord-cursor-peek merged)
      [(Some (tuple k v)) (do (assert (= k "a")) (assert (= v 1)))]
      [(None) (assert false)])
    ;; Stack-safe filter over 200,000 items
    (let [cnt (stream-fold (fn [acc _] (+ acc 1)) 0
                (stream-filter (fn [x] (= (% x 1000) 0))
                  (stream-range 0 200000)))]
      (assert (= cnt 200))
      (println "RFC59_OK"))))
```

---

## 7. Testing & Verification Plan

1. **Stream combinator tests (`tests/storage_stream.rs`):**
   - `stream-empty`, `stream-singleton`, `stream-unfold`, `stream-range`, `stream-from-array`, `stream-map`, `stream-filter`, `stream-filter-map`, `stream-take`, `stream-drop`, `stream-take-while`, `stream-concat`, `stream-zip`, `stream-merge-sorted`.
   - `stream-try-fold`: verify short-circuiting immediately on `(Err e)` without pulling subsequent elements (verified by placing an `(unreachable)` trap after the error element).
   - **Tail-call stress test:** Filter 1,000,000 elements where only 10 match and consume with `stream-fold`, asserting zero Wasm stack overflow under `wasmtime`.
2. **Seekable `OrdCursor` tests:**
   - `ord-cursor-from-array`: `peek` idempotency, `next` exhaustion, `seek-ge` and `seek-le` for exact hits, gaps between keys, before-min, after-max, and empty arrays.
   - `ord-cursor-merge` and `ord-cursor-merge-many` (0, 1, 2, 5, and 16 cursors): both `KeepAll` and `PreferLeft` duplicate policies, interleaved `seek-ge` / `seek-le` after partial consumption, and `BytesView` keys with `bytes-view-cmp`.
   - Snapshot persistence: re-iterating an earlier `OrdCursor` binding after advancing a derived cursor produces identical results.
   - Record field-name collision test: user record sharing `next-fn`, `peek-fn`, `seek-ge-fn`, `seek-le-fn` fields compiles cleanly.
