# RFC-56: Pure Checksums and Non-Cryptographic Hashing (`std/checksum.wilo`: CRC32C, XXH64, SipHash-2-4)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-3 (`docs/rfcs/rfc-3.md`), RFC-5 (`docs/rfcs/rfc-5.md`), RFC-8 (`docs/rfcs/rfc-8.md`), RFC-54 (`docs/rfcs/rfc-54.md`)
- **Target:** Pure-Wilo `std/checksum.wilo` (zero compiler changes)

---

## 1. Summary

Every durable storage engine needs deterministic, cross-platform integrity checks and fast, well-distributed hash functions whose outputs are **stable across compiler versions** (unlike RFC-11's internal `(hash x)` built-in, which explicitly reserves the right to change algorithms).

RFC-56 specifies `std/checksum.wilo`, a pure-Wilo module with **zero compiler changes** and **zero external crates**, implementing three industry-standard algorithms over `BytesView` (RFC-54) using RFC-5 bitwise primitives and immutable precomputed lookup tables:

1. **CRC32C (Castagnoli, polynomial `0x82F63B78`):** Table-driven (slicing-by-4) and incremental streaming CRC32C, plus LevelDB/RocksDB-compatible `crc32c-mask` and `crc32c-unmask`.
2. **XXH64 (official xxHash64 specification):** High-throughput 64-bit seeded hashing (both one-shot and incremental streaming) for SSTable block fingerprinting, Bloom filters, and partitioning.
3. **SipHash-2-4 (keyed 128-bit key → 64-bit MAC/hash):** HashDoS-resistant keyed hashing and dual-seed Kirsch-Mitzenmacher hash pairs (`(tuple i64 i64)`) for Bloom, Ribbon, and Cuckoo filters.

### Goals
- Bit-exact compliance with the official CRC32C (RFC 3720 / iSCSI), xxHash64, and SipHash-2-4 test vectors.
- Purely immutable implementation with zero global mutable state; precomputed CRC32C lookup tables are immutable `(array i32)` records built once and threaded explicitly by callers.
- Incremental streaming APIs (`init` / `update` / `finalize`) so WAL records and SSTable blocks can checksum header + payload + type tag without concatenating them into a temporary buffer.
- Tail-recursive hot loops (`return_call`) with zero heap allocations during hashing.

### Non-Goals
- Cryptographic digests (SHA-256, BLAKE3) or constant-time cryptographic MAC verification (deferred to a dedicated crypto RFC).
- Hardware SIMD / Wasm `v128` intrinsics or CPU-specific `crc32` instructions (WasmGC core MVP has no scalar CRC32 instruction).
- Replacing RFC-11's compiler-internal `hash` built-in for in-memory `HashMap`.

---

## 2. Motivation for Functional KV, LSM-Trees, and WAL Integrity

- **WAL & SSTable corruption detection:** Every WAL fragment and SSTable block stores a masked CRC32C trailer. On replay or read, the engine incrementally feeds `[block_payload, compression_type_byte]` into `crc32c-update` and compares against the unmasked stored checksum—catching torn writes and bit flips before decoding.
- **Why masked CRC32C?** Per LevelDB/RocksDB, storing raw CRC32C inside a payload that may itself be embedded in another CRC32C-checked frame weakens error detection (the CRC of a frame ending in its own CRC is a fixed constant). Rotating and adding `0xA282EAD8` breaks that algebraic cancellation.
- **Stable on-disk filters:** Bloom and Ribbon filters persisted in SSTable metablocks require a hash function whose bit output is permanently fixed by specification (`xxh64` / `siphash-2-4`), never drifting when the Wilo compiler changes internal `HashMap` hashing.

---

## 3. Data Representation & Algorithm Specifications

### 3.1 CRC32C (Castagnoli) & Slicing-by-4 Table

Wilo has no mutable module globals, so the precomputed slicing-by-4 table is an immutable record constructed once (e.g., at database open) using RFC-3 `array-init` and passed explicitly:

```clojure
;; Immutable slicing-by-4 lookup tables (4 x 256 = 1024 i32 entries = 4 KiB).
(defrecord Crc32cTable
  [^(array i32) t0
   ^(array i32) t1
   ^(array i32) t2
   ^(array i32) t3])

;; Incremental CRC32C accumulator (stores running bitwise-inverted CRC).
(defrecord Crc32cState
  [^i32 crc])
```

- **Polynomial (bit-reversed Castagnoli):** `0x82F63B78` (`-2097792136i32` in signed two's-complement `i32`).
- **Table generation (`crc32c-make-table`):**
  - `t0[i]` computes 8 rounds of `(if (!= (bit-and c 1i32) 0i32) (bit-xor (shr-u c 1i32) -2097792136i32) (shr-u c 1i32))` starting from `c = i`.
  - `t1[i] = (bit-xor (shr-u (t0[i]) 8i32) (t0[(bit-and (t0[i]) 255i32)]))`, and similarly `t2` from `t1` and `t3` from `t2`.
- **Hot loop (`crc32c-update-table`):** Processes 4 bytes per iteration via `bytes-view-get-i32-le`, XORing with `crc` and indexing `t3`/`t2`/`t1`/`t0` (4x fewer dependent loop iterations than byte-at-a-time), then drains the remaining `0..3` tail bytes through `t0`.
- **One-shot convenience (`crc32c`):** For short inputs (`< 64` bytes), runs a zero-allocation bitwise loop; for larger inputs, builds `t0` (256 entries) once for the call. Hot paths (SSTable block reader/writer) reuse a prebuilt `Crc32cTable`.
- **LevelDB / RocksDB Masking:**
  - `crc32c-mask(crc) = (+ (rotr crc 15i32) -1568478504i32)` (`rotr(crc, 15) + 0xA282EAD8`, wrapping 32-bit addition).
  - `crc32c-unmask(masked) = (rotl (- masked -1568478504i32) 15i32)`.

### 3.2 XXH64 (Official xxHash64)

Follows the official xxHash64 specification using exact two's-complement 64-bit prime constants:
- `PRIME64_1 = -7046029288634856825` (`0x9E3779B185EBCA87`)
- `PRIME64_2 = -4417276706812531889` (`0xC2B2AE3D27D4EB4F`)
- `PRIME64_3 =  1609587929392839161` (`0x165667B19E3779F9`)
- `PRIME64_4 = -8796714831421723037` (`0x85EBCA77C2B2AE63`)
- `PRIME64_5 =  2870177450012600261` (`0x27D4EB2F165667C5`)

For inputs `>= 32` bytes, processes 32-byte stripes across four independent 64-bit accumulators `(v1, v2, v3, v4)` using `bytes-view-get-i64-le`, merges stripes, drains remaining 8-byte, 4-byte, and 1-byte tails, and applies the 3-step avalanche finalizer.

```clojure
;; Pure immutable streaming XXH64 state (buffers < 32-byte tail across updates).
(defrecord Xxh64State
  [^i64 total-len
   ^i64 seed
   ^i64 v1
   ^i64 v2
   ^i64 v3
   ^i64 v4
   ^bytes tail])   ;; length strictly in 0..=31
```

### 3.3 SipHash-2-4 (Keyed 128-bit Key)

Implements Aumasson & Bernstein's SipHash-2-4 specification with 128-bit key `(k0, k1)`:
- Initial state:
  - `v0 = (bit-xor k0 8317987319222330741)` (`0x736f6d6570736575`)
  - `v1 = (bit-xor k1 7237128888997146477)` (`0x646f72616e646f6d`)
  - `v2 = (bit-xor k0 7816392313619706465)` (`0x6c7967656e657261`)
  - `v3 = (bit-xor k1 8387220255154660723)` (`0x7465646279746573`)
- Processes 8-byte little-endian blocks with 2 `sipround` iterations per block, packs `(len & 0xFF) << 56` with the remaining `0..7` bytes into the final block, XORs `v2` with `255` (`0xFF`), executes 4 finalization `sipround` iterations, and returns `(bit-xor (bit-xor v0 v1) (bit-xor v2 v3))`.

---

## 4. Public API & Type Signatures (`std/checksum.wilo`)

Dependencies: `std/option.wilo`, `std/result.wilo`, `std/bytes_view.wilo`. All public functions destructure records via `match`. Internal helpers use `crc32c--*`, `xxh64--*`, and `siphash--*`.

### 4.1 CRC32C API

| Function | Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `crc32c-make-table` | `(fn [] Crc32cTable)` | `O(1)` | Builds immutable 4 KiB slicing-by-4 Castagnoli table |
| `crc32c-init` | `(fn [] Crc32cState)` | `O(1)` | Returns initial state (`crc = -1i32`) |
| `crc32c-update-table` | `(fn [Crc32cTable Crc32cState BytesView] Crc32cState)` | `O(n)` | Feeds `BytesView` into CRC32C state using slicing-by-4 |
| `crc32c-update-byte` | `(fn [Crc32cTable Crc32cState i32] Crc32cState)` | `O(1)` | Feeds a single byte (e.g., compression type tag) |
| `crc32c-finalize` | `(fn [Crc32cState] i32)` | `O(1)` | Finalizes CRC32C (`bit-not crc`) |
| `crc32c-with-table` | `(fn [Crc32cTable BytesView] i32)` | `O(n)` | One-shot CRC32C using caller-supplied table |
| `crc32c` | `(fn [BytesView] i32)` | `O(n)` | Convenience one-shot CRC32C |
| `crc32c-bytes` | `(fn [bytes] i32)` | `O(n)` | Convenience one-shot CRC32C over owned `bytes` |
| `crc32c-mask` | `(fn [i32] i32)` | `O(1)` | LevelDB/RocksDB CRC32C masking transform |
| `crc32c-unmask` | `(fn [i32] i32)` | `O(1)` | Exact inverse of `crc32c-mask` |

### 4.2 XXH64, SipHash-2-4, and Dual-Hash API

| Function | Type | Time | Semantics |
| :--- | :--- | :--- | :--- |
| `xxh64` | `(fn [BytesView i64] i64)` | `O(n)` | One-shot xxHash64 with 64-bit `seed` |
| `xxh64-bytes` | `(fn [bytes i64] i64)` | `O(n)` | Convenience one-shot xxHash64 over owned `bytes` |
| `xxh64-init` | `(fn [i64] Xxh64State)` | `O(1)` | Initializes streaming XXH64 state with `seed` |
| `xxh64-update` | `(fn [Xxh64State BytesView] Xxh64State)` | `O(n)` | Feeds a chunk into streaming XXH64 state |
| `xxh64-finalize` | `(fn [Xxh64State] i64)` | `O(1)` | Finalizes streaming XXH64 digest without mutating state |
| `siphash-2-4` | `(fn [i64 i64 BytesView] i64)` | `O(n)` | Keyed SipHash-2-4 over `BytesView` with 128-bit key `(k0, k1)` |
| `siphash-2-4-bytes` | `(fn [i64 i64 bytes] i64)` | `O(n)` | Convenience SipHash-2-4 over owned `bytes` |
| `hash-pair-xxh64` | `(fn [BytesView i64] (tuple i64 i64))` | `O(n)` | Computes `(h1, h2)` with `h2` forced odd for double-hashing filters |
| `hash-pair-siphash` | `(fn [i64 i64 BytesView] (tuple i64 i64))` | `O(n)` | Keyed `(h1, h2)` pair via domain-separated SipHash-2-4 |

---

## 5. Complexity & Pure-Functional Invariants

1. **Zero mutation & snapshot-safe streaming:** `Crc32cState` and `Xxh64State` are purely immutable records. Calling `crc32c-finalize` or `xxh64-finalize` on a prefix state allows computing running checksums at intermediate checkpoints (e.g., incremental WAL headers) without disturbing subsequent updates.
2. **Zero allocation in hot paths:** `crc32c-with-table`, `xxh64`, and `siphash-2-4` allocate **zero** WasmGC heap objects during their inner loops—all accumulators live in Wasm `i32`/`i64` registers and every loop is tail-recursive (`return_call`).
3. **Chunk-boundary invariance:** For any partition `v = a || b || c`, streaming `update` over `a`, `b`, `c` produces the exact same digest as one-shot hashing over `v`.
4. **Exact invertibility of masking:** For all `c : i32`, `(= (crc32c-unmask (crc32c-mask c)) c)`.

---

## 6. Example Usage: SSTable Block Checksum Verification

```clojure
;; Run with: wilo run std/option.wilo std/result.wilo std/bytes_view.wilo std/checksum.wilo app.wilo

(defn block-masked-crc [^Crc32cTable tbl ^BytesView payload ^i32 codec-tag] -> i32
  (let [s0 (crc32c-init)
        s1 (crc32c-update-table tbl s0 payload)
        s2 (crc32c-update-byte tbl s1 codec-tag)]
    (crc32c-mask (crc32c-finalize s2))))

(defn main []
  (let [tbl (crc32c-make-table)
        check (bytes-view-from-bytes (bytes-from-str "123456789"))
        ;; Official Castagnoli CRC32C("123456789") = 0xE3069283 = -486108541i32
        c (crc32c-with-table tbl check)
        m (crc32c-mask c)
        ;; Official XXH64("", 0) = 0xEF46DB3751D8E999 = -1205034819632174695
        h (xxh64 (bytes-view-empty) 0)]
    (assert (= c -486108541i32))
    (assert (= (crc32c-unmask m) c))
    (assert (= h -1205034819632174695))
    (println "RFC56_OK")))
```

---

## 7. Testing & Verification Plan

1. **Official reference test vectors (`tests/storage_checksum.rs`):**
   - **CRC32C:** `""` → `0x00000000`, `"123456789"` → `0xE3069283` (`-486108541i32`), 32 zero bytes → `0x8A9136AA`, 32 `0xFF` bytes → `0x62A8AB43`, ascending `0x00..0x1F` → `0x46DD794E`, descending `0x1F..0x00` → `0x113FDB5C`, plus `crc32c-mask`/`crc32c-unmask` round-trips across edge `i32` values (`0`, `-1`, `i32::MIN`, `i32::MAX`).
   - **XXH64:** `""` (seed `0` → `0xEF46DB3751D8E999`), `"The quick brown fox jumps over the lazy dog"` (seed `0` → `0x0B242D361FDA71BC`), non-zero seeds, lengths `0..=100` crossing 1/4/8/32-byte boundaries.
   - **SipHash-2-4:** Official 15-byte test vector (`0x00..0x0E` with key `0x0706050403020100`, `0x0F0E0D0C0B0A0908` → `0xA129CA6149BE45E5`), plus lengths `0..=64` checking 8-byte padding edge cases.
2. **Chunk-boundary & subview invariance:**
   - Verify `crc32c-update-table` and `xxh64-update` split at every possible offset (`1`, `3`, `7`, `31`, `32`, `33` bytes) match one-shot results identically, including non-zero `BytesView` offsets.
3. **Benchmark (`bench/micro_tests/checksum_4k.wilo`):**
   - Measure throughput of slicing-by-4 `crc32c-with-table` and `xxh64` over 4 KiB pages under `wasmtime`, ensuring zero GC allocations inside the hashing loop.
