# RFC-71: Pure Byte-Arena Chunking and Key-Prefix Interning Pools (`std/arena_chunk.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-8 (`docs/rfcs/rfc-8.md`), RFC-11 (`docs/rfcs/rfc-11.md`), RFC-54 (`docs/rfcs/rfc-54.md`), RFC-58 (`docs/rfcs/rfc-58.md`)
- **Target:** Pure-Wilo append-only chunked byte slab (`ByteArena`, `ArenaRef`, `ArenaBuilder`) and key-prefix interning pool (`InternTable`) in `std/arena_chunk.wilo`

---

## 1. Summary

WasmGC manages every `(array (mut i8))` (`bytes`) allocation as an individual garbage-collected heap object with its own object header, length word, alignment padding, and GC tracing entry. In a MemTable or SSTable index holding 500,000 small 20-byte keys, allocating 500,000 separate `bytes` objects inflates memory usage by `2–3×` and creates massive GC mark-and-sweep pauses. Furthermore, KV keys in structured tables share heavily repeated prefixes (table names, column-family IDs, tenant prefixes, SSTable metadata keys).

RFC-71 introduces **`std/arena_chunk.wilo`**, providing two purely functional WasmGC memory-density primitives:

1. **Chunked Byte Arena (`ByteArena`, `ArenaRef`, `ArenaBuilder`):** Packs arbitrarily many variable-length byte slices contiguously into fixed-size (default **64 KiB**) immutable `bytes` chunks stored in a persistent `(Vec bytes)`. Callers receive compact 12-byte unboxed `(ArenaRef chunk-id offset len)` handles that resolve in `O(1)` to zero-copy RFC-54 `BytesView` slices. Supports both:
   - **Freeze-on-exit `ArenaBuilder`:** Uses an active 64 KiB `bytes-builder` (RFC-8), sealing full chunks with zero-copy `bytes-builder-freeze` for bulk SSTable/index/MemTable-flush construction.
   - **Purely persistent `ByteArena`:** Appends via a bounded small tail slab (default 4 KiB staging) flushed into immutable 64 KiB chunks, giving `O(1)` persistent snapshots where prior `ArenaRef`s stay valid forever.
2. **Key-Prefix Interning Pool (`InternTable` & `InternedKey`):** Pure state-passing deduplication pool combining `(HashMap bytes i32)` with `(Vec ArenaRef)` over a `ByteArena`. Interns repeated key prefixes, column-family names, and metadata keys into compact 32-bit `i32` IDs for `O(1)` integer equality checks and drastically reduced heap footprint.

### Goals
- **>100× WasmGC object-count reduction:** Pack ~3,000 small 20-byte keys into a single 64 KiB immutable `$bytes` chunk instead of 3,000 separate GC arrays.
- **Zero-copy `O(1)` handle dereference:** `(arena-view arena ref)` returns a `BytesView` pointing directly into the sealed chunk with zero byte copying.
- **100% pure & snapshot-safe:** Once an `ArenaRef` or `InternId` is returned, it resolves to the **exact same bytes** in the returned arena/table and every descendant version derived from it; older snapshots remain untouched.
- **Oversized payload support:** Payloads larger than `chunk-size` are stored directly in their own dedicated immutable chunk without splitting or extra copying.

### Non-Goals
- Explicit manual `free` / deallocation of individual slices inside a chunk (reclamation happens at MemTable/SSTable/snapshot granularity when WasmGC collects the unreachable `ByteArena`).
- Hidden global interning tables (all interning uses explicit state-passing `(intern-put tbl b) -> (tuple i32 InternTable)`).
- Prefix compression / delta-encoding inside sorted SSTable data blocks (covered by SSTable block encoding RFCs; `InternTable` complements it for in-memory metadata and MemTable key prefixes).

---

## 2. Motivation for Functional KV, LSM, and MemTable Engines

- **MemTable & Index GC Hygiene:** A 64 MiB MemTable with 1,000,000 small keys/values stored as individual `$bytes` values creates ~2,000,000 GC arrays. Packing them into 64 KiB chunks in a `ByteArena` reduces the byte-payload GC object count to **1,024** immutable `$bytes` arrays (~2,000× fewer GC roots/edges).
- **Zero-copy range tombstones & cursors:** RFC-69 `RangeSpan` boundaries and RFC-65 `InternalKey` slices store `BytesView`s backed by `ByteArena` chunks; cloning a view or splitting a key allocates zero byte buffers.
- **Repeated prefixes & metadata:** Column-family names, namespace prefixes (`"orders/2026/"`), and SSTable property keys repeat millions of times. Interning them via `InternTable` replaces 16–64 byte slices with a single 4-byte `i32` ID and turns prefix equality checks into single Wasm `i32.eq` instructions.

---

## 3. Data Representation & WasmGC Layout

### 3.1 Chunked Byte Arena Types

```clojure
;; Compact handle to an immutable byte slice inside a ByteArena.
;; Lowers to an unboxed 12-byte WasmGC struct (3 x i32).
(defrecord ArenaRef
  [^i32 chunk-id
   ^i32 offset
   ^i32 len])

;; Purely persistent append-only chunked byte arena.
;; Chunks 0 ..< (vec-len sealed) are immutable 64 KiB (or oversized) bytes.
;; Active tail batches small persistent appends up to tail-limit before sealing.
(defrecord ByteArena
  [^i32 chunk-size         ;; default 65536 (64 KiB)
   ^i32 tail-limit         ;; default 4096 bytes for persistent copy-on-write tail
   ^(Vec bytes) chunks     ;; sealed immutable chunks (index = chunk-id)
   ^bytes tail             ;; small staging chunk at chunk-id == (vec-len chunks)
   ^i64 total-bytes])      ;; total logical payload bytes stored

;; Single-pass freeze-on-exit arena builder for zero-copy bulk construction.
(defrecord ArenaBuilder
  [^i32 chunk-size
   ^(Vec bytes) sealed     ;; completed 64 KiB chunks
   ^bytes-builder active   ;; current writable chunk (len <= chunk-size)
   ^i64 total-bytes])
```

- **Persistent append semantics (`arena-alloc arena src`):**
  1. If `src-len == 0`: return `(tuple (ArenaRef 0i32 0i32 0i32) arena)` with zero allocation.
  2. If `src-len > tail-limit`: append `src` directly as a sealed chunk at `id = (vec-len chunks)` (if `tail` is non-empty, seal `tail` first to preserve strictly monotonic chunk IDs so older snapshots never observe a conflicting `chunk-id`!).
     - *Critical Persistence Invariant:* Because an older snapshot `a0` may already hold an `ArenaRef` pointing into `a0.tail` at `chunk-id = k`, sealing `tail` in a descendant `a1` **always** places the full bytes of `a0.tail` as prefix `[0, tail-len)` of chunk `k` in `a1.chunks`! Therefore, every `ArenaRef` issued by `a0` remains bit-for-bit valid in `a1`, `a2`, ... forever.
  3. Otherwise (`tail-len + src-len <= tail-limit`): `tail' = (bytes-concat tail src)` (at most 4 KiB copy), returning `(ArenaRef (vec-len chunks) tail-len src-len)`.
  4. When `tail-len + src-len > tail-limit`: seal `tail` into `chunks` at `k = (vec-len chunks)`, and start a fresh `tail' = src` at `k + 1`.
- **Bulk construction (`ArenaBuilder`):** For SSTable index loading, MemTable flush, or batch ingestion, `ArenaBuilder` writes directly into an active `bytes-builder` of capacity `chunk-size` (64 KiB) with `O(len)` single copy and zero intermediate `bytes-concat`. When `active-len + src-len > chunk-size`, `active` is frozen via `bytes-builder-freeze`, pushed to `sealed`, and a fresh `bytes-builder-with-capacity chunk-size` begins. Calling `arena-builder-freeze` freezes the final active buffer and produces a `ByteArena` with empty `tail`.

### 3.2 Pure Key-Prefix Interning Pool

```clojure
(defrecord InternStats
  [^i64 unique-count
   ^i64 total-requests
   ^i64 dedup-hits
   ^i64 arena-bytes
   ^i64 chunk-count])

;; Pure state-passing intern table backed by HashMap + Vec + ByteArena.
(defrecord InternTable
  [^(HashMap bytes i32) by-bytes
   ^(Vec ArenaRef) by-id
   ^ByteArena arena
   ^i64 total-requests
   ^i64 dedup-hits])

;; Prefix-interned key: 4-byte prefix ID + compact ArenaRef suffix.
(defrecord InternedKey
  [^i32 prefix-id
   ^ArenaRef suffix])
```

- **Lookup & interning:**
  - `(intern-put tbl b)`: looks up `b` in `by-bytes` (`O(log₃₂ n)`). On hit, increments `total-requests` and `dedup-hits` and returns `(tuple id tbl')` without allocating in `arena`. On miss, allocates `b` in `arena`, assigns `id = (vec-len by-id)`, inserts `b -> id` in `by-bytes` and `ref` in `by-id`.
  - `(intern-resolve tbl id)`: `O(1)` lookup in `by-id` followed by `O(1)` `arena-view` returning `(Option BytesView)`.

---

## 4. Public API & Type Signatures

`std/arena_chunk.wilo` loads after `std/option.wilo`, `std/vec.wilo`, `std/hashmap.wilo`, and `std/bytes_view.wilo`. Internal helpers use `arena--*` and `intern--*`.

### 4.1 ByteArena & ArenaBuilder

| Function | Signature | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `arena-empty` | `(fn [] ByteArena)` | `O(1)` | Creates empty `ByteArena` (`chunk-size = 65536`, `tail-limit = 4096`) |
| `arena-with-config` | `(fn [i32 i32] ByteArena)` | `O(1)` | Creates empty `ByteArena` with custom `(chunk-size, tail-limit)` |
| `arena-alloc` | `(fn [ByteArena bytes] (tuple ArenaRef ByteArena))` | `O(len)` amort. | Persistently stores `bytes` and returns handle + updated arena |
| `arena-alloc-view` | `(fn [ByteArena BytesView] (tuple ArenaRef ByteArena))` | `O(len)` amort. | Copies slice from `BytesView` into arena |
| `arena-view` | `(fn [ByteArena ArenaRef] BytesView)` | `O(1)` | Resolves `ArenaRef` to zero-copy `BytesView`; traps on invalid handle |
| `arena-copy-bytes` | `(fn [ByteArena ArenaRef] bytes)` | `O(len)` | Materializes a standalone `bytes` copy of `ArenaRef` |
| `arena-chunk-count` | `(fn [ByteArena] i64)` | `O(1)` | Number of sealed chunks (+ 1 if `tail` is non-empty) |
| `arena-total-bytes` | `(fn [ByteArena] i64)` | `O(1)` | Total logical bytes stored |
| `arena-builder-new` | `(fn [i32] ArenaBuilder)` | `O(1)` | Creates freeze-on-exit builder with given `chunk-size` (min 256) |
| `arena-builder-alloc` | `(fn [ArenaBuilder bytes] (tuple ArenaRef ArenaBuilder))` | `O(len)` | Appends into active 64 KiB `bytes-builder` (zero intermediate copies) |
| `arena-builder-alloc-view` | `(fn [ArenaBuilder BytesView] (tuple ArenaRef ArenaBuilder))` | `O(len)` | Appends `BytesView` bytes into active builder |
| `arena-builder-freeze` | `(fn [ArenaBuilder] ByteArena)` | `O(1)` | Freezes active chunk and returns immutable `ByteArena` |

### 4.2 InternTable & InternedKey

| Function | Signature | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `intern-empty` | `(fn [] InternTable)` | `O(1)` | Empty pure interning pool |
| `intern-put` | `(fn [InternTable bytes] (tuple i32 InternTable))` | `O(log₃₂ n)` | Interns `bytes`, returning stable `i32` ID and updated table |
| `intern-put-view` | `(fn [InternTable BytesView] (tuple i32 InternTable))` | `O(log₃₂ n)` | Interns slice referenced by `BytesView` |
| `intern-get-id` | `(fn [InternTable bytes] (Option i32))` | `O(log₃₂ n)` | Read-only lookup without inserting |
| `intern-resolve` | `(fn [InternTable i32] (Option BytesView))` | `O(1)` | Zero-copy resolution of `id` to `BytesView` |
| `intern-len` | `(fn [InternTable] i64)` | `O(1)` | Number of unique interned entries |
| `intern-stats` | `(fn [InternTable] InternStats)` | `O(1)` | Returns deduplication hit rate and chunk usage metrics |
| `intern-key-pack` | `(fn [InternTable ByteArena BytesView i64] (tuple InternedKey InternTable ByteArena))` | `O(log₃₂ n + len)` | Splits `key` at `prefix-len`, interns prefix, stores suffix in arena |
| `intern-key-materialize` | `(fn [InternTable ByteArena InternedKey] bytes)` | `O(len)` | Reconstructs full `bytes` key from `prefix-id` + `suffix` |

---

## 5. Complexity & Pure-Functional Invariants

1. **Monotonic Handle Stability:** If `(arena-alloc a0 x)` returns `(tuple r a1)`, then for any chain of subsequent allocations `a1 -> a2 -> ... -> ak`, `(arena-view ak r)` equals `(arena-view a1 r)` equals `x`, and `a0` remains completely unaffected.
2. **Fork-Safe Branching:** If two independent branches `a1 = (arena-alloc a0 x)` and `a2 = (arena-alloc a0 y)` diverge from snapshot `a0`, `a1` and `a2` share all prior sealed chunks in `a0.chunks` without interference; handles minted on `a1` belong to `a1`'s lineage and handles minted on `a2` belong to `a2`'s lineage.
3. **Zero-Copy Resolution:** `arena-view` and `intern-resolve` never call `bytes-slice` or allocate `$bytes` arrays; they construct a 3-field `BytesView` struct pointing directly at the 64 KiB chunk.
4. **Intern ID Bijection:** Within a single `InternTable` lineage, `(= id1 id2)` iff the interned byte sequences are byte-for-byte identical, enabling `O(1)` prefix comparison.
5. **Bounded Chunk Waste:** At most `chunk-size` bytes are unused in the final active chunk; for `ArenaBuilder` with 64 KiB chunks storing 20-byte keys, utilization exceeds `99.9%`.

---

## 6. Example Usage

```clojure
;; Bulk-pack SSTable keys via ArenaBuilder + InternTable prefix deduplication.
(defn pack-tenant-keys [^(array bytes) keys ^i64 prefix-len]
  (let [b0 (arena-builder-new 65536i32)
        t0 (intern-empty)]
    ;; Insert first key's prefix and suffix
    (let [k0 (array-get keys 0)
          v0 (bytes-view-all k0)
          pref (bytes-view-slice v0 0 prefix-len)
          suff (bytes-view-slice v0 prefix-len (bytes-view-len v0))]
      (match (intern-put-view t0 pref)
        [(tuple pid t1)
         (match (arena-builder-alloc-view b0 suff)
           [(tuple sref b1)
            (let [arena (arena-builder-freeze b1)
                  ik    (InternedKey pid sref)]
              (assert (= (intern-key-materialize t1 arena ik) k0))
              (tuple t1 arena ik))])]))))
```

---

## 7. Testing & Verification Plan

1. **Arena persistence & branching tests (`tests/arena_chunk.rs`):** Allocate 5,000 slices across chunk boundaries (`0`, `1`, `17`, `4096`, `65536`, `100_000` bytes); snapshot every 100 allocations; fork two divergent lineages from mid-snapshot; assert every historical `ArenaRef` resolves identically in its snapshot and all descendant arenas.
2. **ArenaBuilder vs ByteArena equivalence:** Verify bulk ingestion via `ArenaBuilder` + `arena-builder-freeze` produces identical resolved `BytesView` contents with `chunk-count == ceil(total / 65536)` (for small slices).
3. **InternTable deduplication tests:** Intern 10,000 keys sharing 50 distinct prefixes; verify `intern-len == 50`, `dedup-hits == 9950`, exact `intern-resolve` round-trips, and `intern-key-pack` / `intern-key-materialize` equality.
4. **Bounds & trap safety:** Verify out-of-bounds `chunk-id`, negative `offset`, or `offset + len > chunk-len` in `arena-view` traps cleanly via `unreachable`.
5. **Benchmark:** `bench/micro_tests/arena_intern_gc.wilo` comparing WasmGC runtime & memory footprint of 200k 24-byte keys stored as individual `bytes` vs `ByteArena` + `InternTable`.
