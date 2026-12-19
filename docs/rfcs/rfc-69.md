# RFC-69: Persistent Fragmented Range Tombstones and Interval Visibility (`std/range_tombstone.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-54 (`docs/rfcs/rfc-54.md`), RFC-59 (`docs/rfcs/rfc-59.md`), RFC-63 (`docs/rfcs/rfc-63.md`), RFC-65 (`docs/rfcs/rfc-65.md`)
- **Target:** Pure-Wilo persistent fragmented range-tombstone table (`std/range_tombstone.wilo`) with `O(log n)` MVCC visibility queries and streaming cursor masking

---

## 1. Summary

Bulk deletion of a key range (`DeleteRange(start, end)`) is essential for multi-tenant drops, time-series retention windows, and SQL `TRUNCATE`/`DROP PARTITION` workloads on top of a KV store. Emitting individual point tombstones for every deleted key causes massive write amplification and bloats MemTables and SSTables. Instead, LSM storage engines store compact **range tombstones** `(start, end, seqno)` representing half-open deleted intervals `[start, end)`.

However, raw range tombstones can overlap arbitrarily across different MVCC sequence numbers (`seqno`). Checking whether a point key `(user_key, key_seqno)` is masked at a given snapshot `read_seqno` requires finding the **maximum `seqno <= read_seqno`** among all tombstones covering `user_key`.

RFC-69 specifies **`std/range_tombstone.wilo`**, a purely functional **fragmented range-tombstone table** (`RangeDelTable`) inspired by RocksDB's `FragmentedRangeTombstoneList` and backed by RFC-63 `FingerTree` (augmented with a `max-end` measure) and immutable sorted spans:

1. **Sweep-Line Fragmentation (`range-del-fragment`):** Converts any unsorted collection of overlapping `RawRangeTombstone`s into pairwise-disjoint, strictly sorted half-open intervals `[start, end)` (`RangeSpan`), each carrying a deduplicated, strictly descending array of covering `seqno`s.
2. **O(log n) MVCC Point Visibility (`range-del-max-covering-seqno`):** Locates the unique covering `RangeSpan` in `O(log s)` time and binary-searches its descending `seqno` stack for the highest `seqno <= snapshot_seqno`.
3. **Streaming Scan & Compaction Masking (`RangeDelCursor`):** Advances monotonically alongside RFC-59 `OrdCursor` / `Stream` merging iterators in **amortized `O(1)` per scanned key**, plus pure table merging (`range-del-merge`) and snapshot-based garbage collection (`range-del-prune-below`).

### Goals
- **Exact MVCC snapshot isolation:** A key written at `key_seqno` is hidden at `read_seqno` iff there exists a covering tombstone with `key_seqno < tomb_seqno <= read_seqno`.
- **Zero-copy key slicing:** All span boundaries are stored as RFC-54 `BytesView` slices referencing existing SSTable/MemTable/arena buffers without copying key bytes.
- **O(log s) point lookup & amortized O(1) scan masking:** Eliminates linear tombstone scans during point gets, range iterations, and compactions.
- **100% purely immutable:** Tables and cursors are persistent values; concurrent/interleaved snapshots share the exact same `RangeDelTable` safely.

### Non-Goals
- Mutating a fragmented table in place on every `DeleteRange` write (MemTables collect raw tombstones in an RFC-65/RFC-61 structure and rebuild or cache a fragmented `RangeDelTable` lazily on read/flush).
- On-disk SSTable range-del block framing (defined by the SSTable format RFC; RFC-69 operates on decoded `RawRangeTombstone` streams and produces/consumes `RangeDelTable`).
- Inclusive-end intervals (`[start, end]`): all intervals follow canonical half-open `[start, end)` semantics where `start < end`.

---

## 2. Motivation for Functional KV, LSM, and MemTable Engines

In an MVCC LSM engine (RFC-65):
- **Point lookup correctness:** When `Get(k, read_seqno)` locates `(k, val_seqno)` in a MemTable or SSTable, any newer range tombstone in the same or higher level with `val_seqno < tomb_seqno <= read_seqno` shadows that value. Fragmentation reduces this check to a single `O(log s)` query per overlapping table.
- **Range scan performance:** During a range scan emitting keys in ascending (or descending) user-key order, re-running binary search per key wastes CPU. A pure functional `RangeDelCursor` tracks the current span index and advances monotonically as keys move forward, yielding `O(1)` amortized visibility checks.
- **Compaction truncation & pruning:** When compacting SSTables with oldest active snapshot `min_snap_seqno`, tombstones superseded by a newer tombstone with `<= min_snap_seqno` (or covering no lower levels at the bottommost level) can be pruned cleanly via pure `range-del-prune-below` and `range-del-clip`.

---

## 3. Data Representation & WasmGC Layout

### 3.1 Core Types

```clojure
;; Unfragmented range deletion record (half-open [start, end) at seqno).
;; Empty/inverted spans (start >= end) are ignored during fragmentation.
(defrecord RawRangeTombstone
  [^BytesView start
   ^BytesView end
   ^i64 seqno])

;; Disjoint fragmented interval [start, end) with unique seqnos sorted DESCENDING.
;; Invariant: start < end, (array-len seqnos) >= 1, max-seqno == seqnos[0].
(defrecord RangeSpan
  [^BytesView start
   ^BytesView end
   ^(array i64) seqnos
   ^i64 max-seqno])

;; Monoid annotation for FingerTree range queries (RFC-63).
(defrecord RangeDelMeasure
  [^i64 span-count
   ^i64 max-seqno
   ^(Option BytesView) max-end])

;; Immutable fragmented range-tombstone table.
;; Stores both an indexed FingerTree (for O(log s) split/concat/merge)
;; and a compact Vec for O(1) indexed cursor stepping and binary search.
(defrecord RangeDelTable
  [^(FingerTree RangeDelMeasure RangeSpan) tree
   ^(Vec RangeSpan) spans
   ^(Option BytesView) min-start
   ^(Option BytesView) max-end
   ^i64 max-seqno
   ^i64 raw-count])

;; Pure functional monotonic scan cursor (pass-and-return state).
(defrecord RangeDelCursor
  [^RangeDelTable table
   ^i64 span-idx
   ^i64 snapshot-seqno])
```

- **WasmGC layout:** Each `RangeSpan` holds two zero-copy `BytesView` structs (pointing into underlying `$bytes`), one packed `(array i64)` of descending sequence numbers (typically length 1–3), and an inline `max-seqno: i64` fast-path field so queries with `snapshot-seqno >= max-seqno` avoid touching the `seqnos` array altogether.

### 3.2 Sweep-Line Fragmentation Algorithm (`range-del-fragment`)

Given `m` `RawRangeTombstone` inputs:
1. Discard degenerate tombstones where `(>= (bytes-view-cmp start end) 0)`. If none remain, return `(range-del-empty)`.
2. Emit `2m` boundary events: `(Event start true seqno)` (open) and `(Event end false seqno)` (close).
3. Sort events by `(bytes-view-cmp key)` ascending (using deterministic merge sort in pure Wilo; close events processed before or batched with open events at identical keys).
4. Sweep through unique boundary keys `k_0 < k_1 < ... < k_r`:
   - Maintain the active multiset of `seqno`s (an RFC-61 `(BTreeMap i64 i64)` mapping `seqno -> active_count`, since distinct active seqnos at one point are typically small).
   - At boundary `k_i`:
     - If `i > 0` and the active set is non-empty, emit `(RangeSpan k_{i-1} k_i (desc-keys active) max-active)`.
     - Apply all close events (`decrement / delete`) and open events (`increment`) at key `k_i`.
5. **Coalescing adjacent identical spans:** If two adjacent emitted spans satisfy `prev.end == cur.start` and identical `seqnos` arrays (e.g., `[a, b)` and `[b, c)` deleted at the same `seqno`), merge them into `[a, c)` to minimize span count.
6. Build `spans: (Vec RangeSpan)` and `tree: (FingerTree RangeDelMeasure RangeSpan)` in a single `O(s)` pass.

### 3.3 Point Query & Monotonic Cursor Algorithms

- **Point visibility (`range-del-max-covering-seqno table key snapshot-seqno`):**
  1. Quick reject: if `table` is empty, or `key < min-start`, or `key >= max-end`, return `(None)` in `O(1)`.
  2. Binary search `spans` (tail-recursive `range-del--bsearch`) for the unique `i` where `spans[i].start <= key < spans[i].end`. If none exists, return `(None)`.
  3. Fast path: if `(<= span.max-seqno snapshot-seqno)`, return `(Some span.max-seqno)`.
  4. Otherwise binary search `span.seqnos` (sorted descending) for the first `s <= snapshot-seqno`; return `(Some s)` or `(None)`.
- **Monotonic forward cursor (`range-del-cursor-covering-seqno cursor key`):**
  - Advances `span-idx` forward while `(< span-idx (vec-len spans))` and `(>= (bytes-view-cmp key span.end) 0)`.
  - If `span-idx` is in bounds and `(>= (bytes-view-cmp key span.start) 0)`, inspects `span.seqnos` at `snapshot-seqno` and returns `(tuple (Option i64) cursor')`; else returns `(tuple (None) cursor')`.
  - Total work across an entire scan of `K` keys and `S` spans is `O(K + S)` (**amortized `O(1)` per key**).

---

## 4. Public API & Type Signatures

`std/range_tombstone.wilo` loads after `std/option.wilo`, `std/vec.wilo`, `std/bytes_view.wilo`, `std/stream.wilo`, `std/btree.wilo`, `std/fingertree.wilo`, and `std/memtable.wilo`. Internal helpers use `range-del--*`.

| Function | Signature | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `range-del-empty` | `(fn [] RangeDelTable)` | `O(1)` | Empty fragmented table |
| `range-del-empty?` | `(fn [RangeDelTable] bool)` | `O(1)` | `true` iff span count is 0 |
| `range-del-span-count` | `(fn [RangeDelTable] i64)` | `O(1)` | Number of disjoint fragmented spans |
| `range-del-fragment` | `(fn [(array RawRangeTombstone)] RangeDelTable)` | `O(m log m + s)` | Sweep-line fragments raw tombstones into disjoint `RangeSpan`s |
| `range-del-from-stream` | `(fn [(Stream RawRangeTombstone)] RangeDelTable)` | `O(m log m + s)` | Consumes an RFC-59 stream of raw tombstones and fragments them |
| `range-del-max-covering-seqno` | `(fn [RangeDelTable BytesView i64] (Option i64))` | `O(log s)` | Largest covering `seqno <= snapshot-seqno` for `key`, or `(None)` |
| `range-del-covers-key?` | `(fn [RangeDelTable InternalKey i64] bool)` | `O(log s)` | `true` iff `ik.user-key` is deleted by a tombstone with `ik.seqno < tomb <= snapshot-seqno` |
| `range-del-overlaps?` | `(fn [RangeDelTable BytesView BytesView] bool)` | `O(log s)` | `true` iff any span intersects `[start, end)` |
| `range-del-clip` | `(fn [RangeDelTable BytesView BytesView] RangeDelTable)` | `O(log s + k)` | Returns fragmented table clipped strictly to `[lo, hi)` (for SSTable boundary splits) |
| `range-del-merge` | `(fn [(array RangeDelTable)] RangeDelTable)` | `O(S log S)` | Merges multiple fragmented tables (e.g., MemTable + L0..Ln during compaction) |
| `range-del-prune-below` | `(fn [RangeDelTable i64 bool] RangeDelTable)` | `O(S)` | Drops redundant seqnos below `min-snap-seqno` (and drops all `<= min-snap-seqno` if `bottommost = true`) |
| `range-del-to-stream` | `(fn [RangeDelTable] (Stream RangeSpan))` | `O(1)` lazy | Streams fragmented spans in ascending `start` order |
| `range-del-cursor-new` | `(fn [RangeDelTable i64] RangeDelCursor)` | `O(1)` | Creates a forward monotonic cursor pinned to `snapshot-seqno` |
| `range-del-cursor-seek` | `(fn [RangeDelCursor BytesView] RangeDelCursor)` | `O(log s)` | Repositions cursor to first span with `end > key` |
| `range-del-cursor-covering-seqno` | `(fn [RangeDelCursor BytesView] (tuple (Option i64) RangeDelCursor))` | `O(1)` amort. | Advances cursor for monotonic `key` and returns covering `seqno` |
| `range-del-mask-stream` | `(fn [(Stream (tuple InternalKey BytesView)) RangeDelTable i64] (Stream (tuple InternalKey BytesView)))` | `O(1)`/elem | Lazily filters out entries shadowed by `RangeDelTable` at `snapshot-seqno` |

---

## 5. Complexity & Pure-Functional Invariants

1. **Strict Disjointness & Ordering:** For every `0 <= i < s - 1`, `(<= (bytes-view-cmp spans[i].end spans[i+1].start) 0)`, and for every `i`, `(< (bytes-view-cmp spans[i].start spans[i].end) 0)`.
2. **Descending Unique `seqnos`:** Within each `RangeSpan`, `seqnos[0] > seqnos[1] > ... > seqnos[k-1] >= 0`, and `max-seqno == seqnos[0]`.
3. **Worst-Case Span Bound:** Fragmenting `m` raw tombstones produces at most `2m - 1` disjoint spans.
4. **Snapshot Visibility Exactness:** For any `key`, `val-seqno`, and `snap-seqno`:
   `range-del-covers-key?` returns `true` iff `∃ t ∈ raw` such that `t.start <= key < t.end` and `val-seqno < t.seqno <= snap-seqno`.
   Notably, a write at the **same** `seqno` as a range delete (`val-seqno == tomb-seqno`) is **not** hidden (matching RocksDB WriteBatch ordering where `DeleteRange` precedes newer `Put`s or uses strict `<` when `Put` has higher seqno).
5. **Pure Persistence:** Merging, clipping, and pruning always return new `RangeDelTable` values; snapshots holding older tables remain unaffected.

---

## 6. Example Usage

```clojure
;; Fragment overlapping range tombstones and check MVCC visibility across two snapshots.
(defn range-del-mvcc-demo []
  (let [raw (array
              (RawRangeTombstone (bytes-view-from-str "b") (bytes-view-from-str "f") 10)
              (RawRangeTombstone (bytes-view-from-str "d") (bytes-view-from-str "h") 20))
        tbl (range-del-fragment raw)
        k-e (bytes-view-from-str "e")]
    ;; Fragmented into 3 disjoint spans: [b,d)@{10}, [d,f)@{20,10}, [f,h)@{20}
    (assert (= (range-del-span-count tbl) 3))
    ;; At snapshot 15, key "e" is covered by seqno 10 (seqno 20 is in the future)
    (assert (= (option-unwrap-or (range-del-max-covering-seqno tbl k-e 15) -1) 10))
    ;; At snapshot 25, key "e" is covered by seqno 20
    (assert (= (option-unwrap-or (range-del-max-covering-seqno tbl k-e 25) -1) 20))
    ;; Boundary exclusivity: end key "h" is NOT covered
    (assert (option-none? (range-del-max-covering-seqno tbl (bytes-view-from-str "h") 25)))))
```

---

## 7. Testing & Verification Plan

1. **Model-checking oracle (`tests/range_tombstone.rs`):** Generate 1,000 random overlapping raw tombstone sets (`m ∈ 0..200`, duplicate bounds, nested intervals, identical seqnos, degenerate `start >= end`); compare `range-del-max-covering-seqno` against a brute-force linear oracle across every boundary key, midpoint key, and snapshot seqno.
2. **Disjointness & coalescing invariants:** Assert every produced `RangeDelTable` satisfies strict non-overlap, non-emptiness, descending unique `seqnos`, and coalescing of adjacent equal-seqno spans.
3. **Cursor & stream masking tests:** Verify `range-del-mask-stream` produces identical output to per-key point filtering on ascending `InternalKey` streams, including keys written *after* a range delete (`Put` at seqno 25 inside `[a, z)` deleted at seqno 20 must remain visible).
4. **Compaction operations:** Test `range-del-merge`, `range-del-clip`, and `range-del-prune-below` (both non-bottommost keeping one tombstone `<= min_snap_seqno` and bottommost dropping all `<= min_snap_seqno`).
5. **Benchmark:** `bench/micro_tests/range_tombstone_scan.wilo` measuring sweep-line fragmentation of 10,000 overlapping tombstones and masked scanning of 100,000 keys.
