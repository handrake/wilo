# RFC-68: Pure Functional Bounded Block and Table Caches (`std/cache.wilo`: Segmented LRU, S3-FIFO, Clock-Pro)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-6 (`docs/rfcs/rfc-6.md`), RFC-11 (`docs/rfcs/rfc-11.md`), RFC-63 (`docs/rfcs/rfc-63.md`)
- **Target:** Pure-Wilo state-passing, weight-bounded caches (`std/cache.wilo`) implementing Segmented LRU (SLRU), S3-FIFO, and Clock-Pro over `HashMap` and `FingerTree`

---

## 1. Summary

Storage engines rely on bounded in-memory caches for decoded SSTable data blocks, index/filter blocks, and open table descriptors. Naive LRU caches suffer severe cache pollution during range scans and background compactions, where one-hit-wonder blocks flush hot index and point-lookup blocks out of memory. Furthermore, in a purely immutable language like Wilo, caches cannot rely on hidden global mutable doubly-linked lists or intrusive pointers.

RFC-68 defines **`std/cache.wilo`**, a purely functional, **state-passing**, byte-weight-bounded cache abstraction `(Cache k v)` supporting three scan-resistant eviction policies:

1. **Segmented LRU (SLRU):** Splits capacity into a *Probationary* queue (default 20% weight) and a *Protected* queue (80% weight). New entries enter Probationary; only entries hit at least once promote into Protected, shielding hot blocks from single-pass scans.
2. **S3-FIFO (Simple, Scalable, Scan-Resistant FIFO):** Uses three FIFO queues — *Small* (10% weight), *Main* (90% weight), and a metadata-only *Ghost* queue — backed by RFC-63 persistent `FingerTree` deques. Achieves state-of-the-art hit ratios on Zipfian and scan-heavy KV workloads with zero recency-list relinking on hits (only incrementing a saturating 2-bit frequency counter in the `HashMap`).
3. **Clock-Pro:** Adapts the cold-vs-hot boundary dynamically based on whether evicted cold keys reappear during their test period, handling looping scans larger than cache capacity.

Every mutating or hit-recording operation returns the updated cache explicitly (`(cache-get c k) -> (tuple (Option v) (Cache k v))`), giving callers **O(1) deterministic snapshots** for reproducible testing, shadow-cache simulation, and MVCC-friendly state threading.

### Goals
- **100% purely immutable:** Zero mutable state, zero global caches, zero unsafe pointers; old cache versions remain intact in `O(1)` via structural sharing of RFC-11 `HashMap` and RFC-63 `FingerTree`.
- **Exact byte-weight budgeting:** Every entry carries an explicit `i64` weight (e.g., block byte length); eviction maintains `used-weight <= capacity-weight` at all times.
- **Amortized `O(log n)` operations without O(n) mid-queue deletion:** Uses monotonic generation tickets (`seq: i64`) in queue nodes so promoted/overwritten/removed entries are skipped lazily in `O(1)` amortized time during eviction, with automatic compaction when stale tickets exceed 2× live entries.
- **Built-in observability:** Exact hit/miss/eviction/insertion counters tracked purely in `CacheStats`.

### Non-Goals
- Concurrent lock-free / sharded caches (WasmGC core execution is single-threaded).
- Automatic TTL / wall-clock expiration (can be layered via value timestamps or explicit `cache-remove`).
- Hidden interior mutability or automatic weak-reference eviction.

---

## 2. Motivation for Functional KV, LSM, and MemTable Engines

- **Block & table caching in functional LSMs:** A functional KV engine threads a `DbState` record containing MemTables, manifest metadata, and `(Cache BlockKey bytes)` / `(Cache i64 TableHandle)`. Explicit state-passing integrates cleanly with Wilo's `let` bindings and tail-recursive read pipelines.
- **Scan resistance:** Range scans (`Seek` + `Next`) and compaction reads touch thousands of cold data blocks once. S3-FIFO evicts one-hit blocks immediately from the 10% Small queue without touching the 90% Main queue, preserving hot index, filter (RFC-66/67), and point-lookup blocks.
- **Deterministic replay & A/B policy evaluation:** Because `(Cache k v)` is persistent and deterministic, a test harness can snapshot a warm cache in `O(1)` and replay the exact same trace against SLRU, S3-FIFO, and Clock-Pro with bit-exact reproducibility.

---

## 3. Data Representation & WasmGC Layout

### 3.1 Core Types

```clojure
(deftype CachePolicy
  (PolicySlru i64)          ;; probationary-permille (default 200 = 20%)
  (PolicyS3Fifo i64)        ;; small-permille (default 100 = 10%)
  (PolicyClockPro i64))     ;; initial-cold-permille (default 200 = 20%)

(deftype CacheTier
  (TierProbationary)        ;; SLRU probationary / S3-FIFO small / Clock-Pro cold
  (TierProtected))          ;; SLRU protected    / S3-FIFO main  / Clock-Pro hot

(defrecord CacheStats
  [^i64 hits
   ^i64 misses
   ^i64 insertions
   ^i64 evictions
   ^i64 evicted-weight])

;; Stored in the HAMT index (HashMap k (CacheEntry v)).
(defrecord CacheEntry [v]
  [^v value
   ^i64 weight
   ^i64 seq                 ;; latest live generation ticket
   ^i32 freq                ;; saturating 0..3 access counter (S3-FIFO / Clock-Pro)
   ^CacheTier tier])

;; Lightweight ticket pushed onto FingerTree deques.
(defrecord QueueTicket [k]
  [^k key
   ^i64 seq
   ^i64 weight])

;; Ghost metadata (no value retained; tracks recently evicted keys).
(defrecord GhostEntry
  [^i64 seq
   ^i64 weight])

(defrecord Cache [k v]
  [^CachePolicy policy
   ^i64 capacity-weight
   ^i64 used-weight
   ^i64 tier0-weight        ;; probationary / small / cold current weight
   ^i64 tier1-weight        ;; protected / main / hot current weight
   ^i64 tier0-budget        ;; adaptive for Clock-Pro, fixed fraction for SLRU/S3-FIFO
   ^i64 next-seq
   ^(HashMap k (CacheEntry v)) entries
   ^(FingerTree i64 (QueueTicket k)) q0       ;; probationary / small / cold FIFO
   ^(FingerTree i64 (QueueTicket k)) q1       ;; protected / main / hot FIFO
   ^(HashMap k GhostEntry) ghost-map          ;; S3-FIFO ghost / Clock-Pro test set
   ^(FingerTree i64 (QueueTicket k)) ghost-q  ;; bounded FIFO for ghost eviction
   ^i64 ghost-weight
   ^CacheStats stats])
```

- **WasmGC layout:** Every `Cache` transition allocates only the updated `Cache` root struct (`~14` unboxed scalars/refs) plus path-copied HAMT (`O(log₃₂ n)`) and `FingerTree` (`O(1)` amortized deque ends) nodes. Cached values `v` (such as 4 KiB `$bytes` blocks) are **never copied** on cache hits or promotions.
- **Lazy Tombstone Elision:** When key `k` is updated, removed, or promoted, its `CacheEntry.seq` increments to `next-seq`. Any older `(QueueTicket k old-seq _)` remaining inside `q0` or `q1` is skipped in `O(1)` when popped at the head because `old-seq != entry.seq` (or `k` is absent from `entries`). If `(+ (ft-len q0) (ft-len q1)) > (* 2 (+ (hashmap-len entries) 16))`, `cache--compact-queues` filters stale tickets in one `O(n)` pass, guaranteeing `O(1)` amortized overhead per operation and bounded memory.

### 3.2 Policy Semantics

- **SLRU (`PolicySlru p`):**
  - `cache-get` hit on `TierProbationary`: increments `seq`, moves ticket to back of `q1` (`TierProtected`); if `tier1-weight > cap - tier0-budget`, pops head of `q1` and demotes it to back of `q0`.
  - `cache-get` hit on `TierProtected`: increments `seq`, pushes fresh ticket to back of `q1` (pure LRU refresh).
  - `cache-put` miss: inserts into `q0`, then evicts from `q0` (and `q1` if `q0` empties) until `used-weight <= capacity-weight`.
- **S3-FIFO (`PolicyS3Fifo s`):**
  - `cache-get` hit: increments `freq = (min 3i32 (+ freq 1i32))` in `entries` **without touching `q0` or `q1`** (only a single HAMT update — dramatically fewer allocations than LRU!).
  - `cache-put` miss: if `k` is in `ghost-map`, remove from ghost and insert directly into `q1` (`TierProtected`, `freq = 0`); otherwise insert into `q0` (`TierProbationary`, `freq = 0`).
  - Eviction: while `used-weight > capacity-weight`:
    - If `tier0-weight > tier0-budget` (or `q1` empty): pop live head `e` from `q0`. If `e.freq > 0`, promote to `q1` with `freq = 0`; else evict `e` and record `k` in `ghost-map`/`ghost-q` (trimming `ghost-q` while `ghost-weight > capacity-weight`).
    - Else pop live head `e` from `q1`: if `e.freq > 0`, decrement `freq` and push back to `q1` (second-chance clock); else evict `e`.
- **Clock-Pro (`PolicyClockPro c`):**
  - Uses `q0` (cold hand), `q1` (hot hand), and `ghost-q` (test period).
  - A miss on a key present in `ghost-map` promotes it to `TierProtected` (`q1`) and **increases** `tier0-budget` by `weight` (clamped to `[5%, 80%]` of `capacity-weight`); evicting an unreferenced cold entry from `q0` that leaves the test period **decreases** `tier0-budget`.

---

## 4. Public API & Type Signatures

`std/cache.wilo` loads after `std/option.wilo`, `std/hashmap.wilo`, and `std/fingertree.wilo`. Internal helpers use `cache--*`; all public functions destructure via `match`.

| Function | Signature | Amortized Time | Semantics |
| :--- | :--- | :--- | :--- |
| `cache-new` | `forall (k: Hash) v. (fn [CachePolicy i64] (Cache k v))` | `O(1)` | Creates an empty cache with policy and `capacity-weight >= 0` |
| `cache-new-slru` | `forall (k: Hash) v. (fn [i64] (Cache k v))` | `O(1)` | Shorthand for `(cache-new (PolicySlru 200) cap)` |
| `cache-new-s3fifo` | `forall (k: Hash) v. (fn [i64] (Cache k v))` | `O(1)` | Shorthand for `(cache-new (PolicyS3Fifo 100) cap)` |
| `cache-new-clockpro` | `forall (k: Hash) v. (fn [i64] (Cache k v))` | `O(1)` | Shorthand for `(cache-new (PolicyClockPro 200) cap)` |
| `cache-get` | `forall (k: Hash) v. (fn [(Cache k v) k] (tuple (Option v) (Cache k v)))` | `O(log n)` | Looks up `k`, updates policy state & hit/miss stats, returns `(tuple opt cache')` |
| `cache-peek` | `forall (k: Hash) v. (fn [(Cache k v) k] (Option v))` | `O(log₃₂ n)` | Read-only lookup without altering eviction state or stats |
| `cache-contains?` | `forall (k: Hash) v. (fn [(Cache k v) k] bool)` | `O(log₃₂ n)` | Pure membership check without altering eviction state |
| `cache-put` | `forall (k: Hash) v. (fn [(Cache k v) k v i64] (Cache k v))` | `O(log n)` | Inserts/overwrites `k -> v` with `weight >= 0`, evicting to stay within capacity |
| `cache-put-with-evicted` | `forall (k: Hash) v. (fn [(Cache k v) k v i64] (tuple (Vec (tuple k v)) (Cache k v)))` | `O(log n)` | Like `cache-put`, also returning evicted `(k, v)` pairs (for metrics or write-back hooks) |
| `cache-remove` | `forall (k: Hash) v. (fn [(Cache k v) k] (tuple (Option v) (Cache k v)))` | `O(log₃₂ n)` | Removes `k` if present and reclaims its weight |
| `cache-resize` | `forall (k: Hash) v. (fn [(Cache k v) i64] (Cache k v))` | `O(e log n)` | Updates `capacity-weight`, evicting `e` excess entries immediately |
| `cache-clear` | `forall (k: Hash) v. (fn [(Cache k v)] (Cache k v))` | `O(1)` | Empties all entries and ghost queues while keeping policy & capacity |
| `cache-len` | `forall k v. (fn [(Cache k v)] i64)` | `O(1)` | Number of live cached entries |
| `cache-weight` | `forall k v. (fn [(Cache k v)] i64)` | `O(1)` | Current `used-weight` |
| `cache-capacity` | `forall k v. (fn [(Cache k v)] i64)` | `O(1)` | Configured `capacity-weight` |
| `cache-stats` | `forall k v. (fn [(Cache k v)] CacheStats)` | `O(1)` | Returns hit/miss/eviction counters |
| `cache-reset-stats` | `forall k v. (fn [(Cache k v)] (Cache k v))` | `O(1)` | Resets counters to zero without touching entries |

---

## 5. Complexity & Pure-Functional Invariants

1. **Weight Budget Invariant:** After every `cache-put`, `cache-remove`, and `cache-resize`, `0 <= used-weight <= capacity-weight` and `used-weight == (+ tier0-weight tier1-weight)` equals the exact sum of live entry weights.
2. **Oversized Entry Rule:** If `(> weight capacity-weight)` (or `(< weight 0)` traps via `unreachable`), `cache-put` does not retain the oversized item (it removes any prior binding for `k` and leaves the remaining hot cache intact rather than flushing the whole cache for one giant block).
3. **S3-FIFO Low-Allocation Hits:** A `cache-get` hit under `PolicyS3Fifo` updates only `entries` (`HashMap`) and `stats`, performing zero `FingerTree` updates.
4. **Snapshot Persistence:** Capturing `c0` before running a simulated compaction scan `c1` leaves `c0` completely unchanged in `O(1)` time and zero extra copy cost.
5. **Tail-Recursive Eviction Loop:** `cache--evict-until` is strictly tail-recursive (`return_call`), handling arbitrarily large evictions (e.g., `cache-resize` shrinking by 10,000 blocks) in `O(1)` stack space.

---

## 6. Example Usage

```clojure
;; Pure state-passing SSTable block lookup with S3-FIFO block cache.
(defn read-block-cached [^(Cache bytes bytes) cache ^bytes block-key ^(fn [bytes] bytes) load-from-disk]
  -> (tuple bytes (Cache bytes bytes))
  (match (cache-get cache block-key)
    [(tuple (Some blk) cache1)
     (tuple blk cache1)]
    [(tuple (None) cache1)
     (let [blk (load-from-disk block-key)
           cache2 (cache-put cache1 block-key blk (bytes-len blk))]
       (tuple blk cache2))]))

(defn compare-policies-on-snapshot []
  (let [c-slru (cache-new-slru 65536)
        c-s3   (cache-new-s3fifo 65536)
        c-s3-1 (cache-put c-s3 (bytes-from-str "idx:0") (bytes-from-str "block0") 4096)
        snap   c-s3-1 ;; O(1) persistent snapshot
        res    (cache-get c-s3-1 (bytes-from-str "idx:0"))]
    (match res
      [(tuple (Some _) c-s3-2)
       (do
         (assert (= (get (cache-stats snap) hits) 0))
         (assert (= (get (cache-stats c-s3-2) hits) 1))
         (assert (= (cache-weight c-slru) 0)))]
      [(tuple (None) _) (unreachable)])))
```

---

## 7. Testing & Verification Plan

1. **Invariant property suite (`tests/cache.rs`):** Run randomized sequences of `put`, `get`, `peek`, `remove`, `resize`, and `clear` across `SLRU`, `S3-FIFO`, and `Clock-Pro`; assert after every step that `used-weight <= capacity-weight`, `used-weight` equals the exact sum of entry weights, `tier0-weight + tier1-weight == used-weight`, and queue sizes remain bounded by `<= 2 * (len + 16)`.
2. **Scan-resistance verification:** Warm cache with 100 hot blocks (accessed 3× each), then stream 1,000 one-hit scan blocks; verify `SLRU`, `S3-FIFO`, and `Clock-Pro` retain `>= 75%` of the hot working set (whereas naive LRU retains `0%`).
3. **Ghost & adaptive promotion tests:** Verify S3-FIFO ghost-hit promotion directly to `TierProtected`, and Clock-Pro `tier0-budget` adaptation on looping scans.
4. **Persistence & edge-case tests:** Verify O(1) snapshots remain isolated after subsequent mutations; test `capacity = 0`, `weight = 0`, oversized items `weight > capacity`, overwriting existing keys with smaller/larger weights, and removing missing keys.
5. **Benchmark:** `bench/micro_tests/cache_zipf_scan.wilo` executing 200k Zipfian + sequential-scan requests comparing hit ratio and WasmGC throughput of SLRU, S3-FIFO, and Clock-Pro.
