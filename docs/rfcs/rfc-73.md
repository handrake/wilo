# RFC-73: Crash-Safe Write-Ahead Log (WAL) Framing and Torn-Write Recovery (`std/wal.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-54 (`docs/rfcs/rfc-54.md`), RFC-55 (`docs/rfcs/rfc-55.md`), RFC-56 (`docs/rfcs/rfc-56.md`), RFC-59 (`docs/rfcs/rfc-59.md`), RFC-65 (`docs/rfcs/rfc-65.md`), RFC-72 (`docs/rfcs/rfc-72.md`)
- **Target:** LevelDB/RocksDB-style 32 KiB block-aligned Write-Ahead Log framing with masked CRC32C checksums, configurable durability policies, and pure streaming torn-tail recovery

---

## 1. Summary

Every write accepted by an LSM engine enters the in-memory `MemTable` (RFC-65) before eventually flushing to an immutable SSTable. Without a durable **Write-Ahead Log (WAL)**, a crash before flush loses committed writes. Conversely, naive append-only logs break on **torn writes**—when power fails mid-record, leaving a partial header, partial payload, or trailing zero bytes.

RFC-73 specifies `std/wal.wilo`, a pure-Wilo implementation of LevelDB/RocksDB's **32 KiB block-aligned physical record format**:
- Arbitrary-length logical payloads (RFC-65 `WriteBatch`es, or RFC-76 `VersionEdit`s in `MANIFEST-NNNNNN`) are fragmented across 32 KiB physical blocks with 7-byte masked-CRC32C headers (`Full | First | Middle | Last`).
- Configurable durability policy (`SyncAlways`, `SyncPeriodic`, `SyncNone`) invokes RFC-72 `storage-datasync` / `storage-sync` through any `(StorageBackend s)`.
- Pure streaming replay (`wal-replay` and `wal-replay-records`) verifies checksums, reassembles fragmented records, cleanly stops at a torn EOF tail, and returns the exact `valid-offset` for safe truncation.

### Goals
- Provide a single battle-tested framing layer shared by both **KV WALs** (`000001.wal`) and **LSM MANIFEST logs** (`MANIFEST-000001`, RFC-76).
- Detect single-bit corruption, truncated headers, truncated payloads, and broken `First`/`Middle`/`Last` fragment sequences via RFC-56 masked CRC32C.
- Distinguish **recoverable torn tails at EOF** from **fatal mid-log corruption**.
- Keep `WalWriter` strictly immutable (state-passing functional updates) and independent of OS files via RFC-72 `(StorageBackend s)`.

### Non-Goals
- Concurrent multi-writer WAL group commit (Wasm is single-threaded).
- Recycled/preallocated WAL files with generation numbers (`Recyclable` record types; deferred until post-MVP).
- Compression of WAL payloads (WALs prioritize low-latency sequential writes).

---

## 2. Motivation for Functional KV/LSM/MemTable

1. **Decoupled Durability:** Separating physical log framing (`wal-append-record` / `wal-replay-records`) from batch encoding (`wal-append-batch` / `wal-replay`) avoids duplicating checksum and torn-write logic between the KV write path and the Manifest metadata log.
2. **Deterministic Verification:** Because `std/wal.wilo` threads `(StorageBackend s)` and returns immutable `(WalWriter)` snapshots, RFC-77's `MemFS` can inject a crash at **every single byte offset** of a multi-block `WriteBatch` write and prove `wal-replay` never returns half a batch or panics.
3. **Scratch-Buffer Efficiency:** 32 KiB physical blocks (`32,768` B) fit cleanly inside a single 61,440 B chunk of Wilo's 1-page WASI scratch buffer (RFC-72), allowing each `storage-pread` during replay to fetch a full aligned block in one WASI call.

---

## 3. On-Disk Binary Layout & WasmGC Data Structures

### 3.1 Physical Block & Record Layout
A WAL file is partitioned into fixed **`WAL_BLOCK_SIZE = 32768`** byte blocks. No 7-byte physical header ever crosses a 32 KiB boundary.

```text
+-------------------------------------------------------------------+
| 32 KiB Block (32,768 bytes)                                       |
| +---------------+---------------+-----+-------------------------+ |
| | Record 1      | Record 2      | ... | Zero Trailer (0..6 B)   | |
| +---------------+---------------+-----+-------------------------+ |
+-------------------------------------------------------------------+

Physical Record Format (7-byte header + payload):
+-------------------+------------------+-----------+----------------+
| masked_crc32c (4B)| length (u16 LE)  | type (1B) | payload (len B)|
| offset 0..4       | offset 4..6      | offset 6  | offset 7..7+len|
+-------------------+------------------+-----------+----------------+
```

- **`masked_crc32c` (`i32` LE):** RFC-56 CRC32C computed over `[type_byte || payload]`, then masked with LevelDB's invertible rotation to avoid zero-CRC fixed points when logs are embedded inside checksummed archives:
  `mask(crc) = ((crc >>> 15) | (crc << 17)) + 0xA282EAD8` (unsigned 32-bit arithmetic).
- **`length` (`u16` LE):** Payload length in bytes (`0 <= length <= 32761`).
- **`type` (`u8`):**
  - `0` (`WalZero`): Reserved / zero-padded trailer bytes.
  - `1` (`WalFull`): Complete logical record contained in a single fragment.
  - `2` (`WalFirst`): First fragment of a multi-block logical record.
  - `3` (`WalMiddle`): Intermediate fragment of a multi-block logical record.
  - `4` (`WalLast`): Final fragment of a multi-block logical record.
- **Block-Tail Rule:** Let `leftover = 32768 - block_offset`.
  - If `leftover < 7`: emit `leftover` zero (`0x00`) bytes to advance `block_offset` to `0` of the next block before writing the header.
  - If `leftover == 7` and payload is non-empty: emit an empty `WalFirst` fragment (`length = 0`) or zero-pad? Standard LevelDB emits a 0-length `WalFirst` fragment (7 bytes), advancing cleanly to the next block for `WalMiddle`/`WalLast`; readers accept both a 7-byte 0-length fragment and `< 7`-byte zero padding.

### 3.2 WasmGC Data Structures (`std/wal.wilo`)

```clojure
(deftype WalSyncPolicy
  (SyncAlways)             ;; datasync after every logical record
  (SyncPeriodic i64)       ;; datasync once bytes-since-sync >= threshold
  (SyncNone))              ;; caller invokes wal-sync explicitly

(deftype WalRecoveryMode
  (RecoverTruncateTornTail) ;; stop cleanly at torn EOF tail, return valid-offset
  (RecoverStrict))          ;; treat any trailing partial/corrupt bytes as Err

(deftype WalError
  (WalIo StorageError)
  (WalCorruptChecksum i64 i32 i32) ;; (file-offset, expected-crc, actual-crc)
  (WalCorruptFraming i64 str)      ;; (file-offset, detail)
  (WalBadBatch i64 str))           ;; (file-offset, WriteBatch decode error)

(defrecord WalWriter
  [^FileHandle handle
   ^str path
   ^i64 file-offset
   ^i64 block-offset        ;; 0..32767 within current 32 KiB block
   ^WalSyncPolicy sync-policy
   ^i64 bytes-since-sync])
```

---

## 4. Complete Public API & Type Signatures (`std/wal.wilo`)

Requires `std/option.wilo`, `std/result.wilo`, `std/vec.wilo`, `std/bytes_view.wilo` (RFC-54), `std/encoding.wilo` (RFC-55), `std/checksum.wilo` (RFC-56), `std/stream.wilo` (RFC-59), `std/memtable.wilo` (RFC-65), and `std/storage.wilo` (RFC-72).

### Generic Record Layer (Reused by RFC-76 `MANIFEST`)

| Function | Signature | Semantics |
| :--- | :--- | :--- |
| `wal-open-writer` | `(fn [(StorageBackend s) s str WalSyncPolicy] (tuple s (Result WalWriter WalError)))` | Opens/creates WAL in `OpenWriteAppend`, queries current size to compute `block-offset = size % 32768` |
| `wal-append-record` | `(fn [(StorageBackend s) s WalWriter bytes] (tuple s (Result WalWriter WalError)))` | Fragments `bytes` into 32 KiB-aligned physical records, appends via `storage-append`, and applies `sync-policy` |
| `wal-sync` | `(fn [(StorageBackend s) s WalWriter] (tuple s (Result WalWriter WalError)))` | Calls `storage-datasync` and resets `bytes-since-sync` to `0` |
| `wal-close` | `(fn [(StorageBackend s) s WalWriter] (tuple s (Result unit WalError)))` | Flushes pending sync if `SyncAlways` and closes `FileHandle` |
| `wal-replay-records` | `(fn [(StorageBackend s) s str WalRecoveryMode] (tuple s (Result (tuple (Vec bytes) i64) WalError)))` | Replays all complete raw records and returns `(tuple records valid-offset)` |
| `wal-record-stream` | `(fn [(Vec bytes)] (Stream bytes))` | Adapts replayed records into an RFC-59 lazy `Stream` |

### `WriteBatch` Layer (RFC-65)

| Function | Signature | Semantics |
| :--- | :--- | :--- |
| `wal-append-batch` | `(fn [(StorageBackend s) s WalWriter WriteBatch] (tuple s (Result WalWriter WalError)))` | Serializes `WriteBatch` (RFC-65) and delegates to `wal-append-record` |
| `wal-replay` | `(fn [(StorageBackend s) s str WalRecoveryMode] (tuple s (Result (tuple (Vec WriteBatch) i64) WalError)))` | Replays all valid `WriteBatch`es and returns `(tuple batches valid-offset)` |
| `wal-truncate-to-valid` | `(fn [(StorageBackend s) s str i64] (tuple s (Result unit WalError)))` | Opens WAL read-write, truncates to `valid-offset`, and `storage-sync`s |

Internal helpers follow `wal--*`: `wal--mask-crc`, `wal--unmask-crc`, `wal--encode-physical`, `wal--fragment-record`, `wal--read-block`, `wal--step-replay`.

---

## 5. Crash-Safety & Pure-Functional Invariants

1. **Torn-Tail vs. Mid-Log Corruption Distinction:**
   - During replay, `wal--step-replay` tracks `last_valid_offset` (byte offset immediately after the last complete `WalFull` or `WalLast` record) and `file_size`.
   - Under `RecoverTruncateTornTail`, a truncated header (`< 7` bytes remaining at EOF), truncated payload (`offset + 7 + len > file_size`), all-zero trailing bytes, checksum mismatch in the **final incomplete block/record at EOF**, or an unclosed `WalFirst`/`WalMiddle` sequence at EOF terminates replay cleanly and returns `(Ok (tuple records last_valid_offset))`.
   - Any checksum mismatch or invalid fragment transition (`WalMiddle` without `WalFirst`, `WalFull` inside an active fragment) occurring **before** the tail block—where subsequent bytes remain in earlier blocks—returns `(Err (WalCorruptChecksum ...))` or `(Err (WalCorruptFraming ...))` immediately.
2. **Atomic Record Assembly:** Multi-fragment writes build all physical fragments for a logical record into a single `bytes-builder` (frozen via RFC-8 `bytes-builder-freeze`) before issuing `storage-append`, minimizing WASI syscall overhead.
3. **Immutable Writer State:** `WalWriter` has no mutable fields; appending returns an updated `WalWriter`. If `storage-append` fails, the caller still holds the previous `WalWriter` offset and must reopen/truncate before retrying.
4. **Post-Recovery Truncation:** After `wal-replay` reports `valid-offset < file-size`, callers invoke `wal-truncate-to-valid` before reopening for append so future records start cleanly on a verified boundary.

---

## 6. Example Usage

```clojure
(defn log-and-recover [backend st ^WriteBatch b1 ^WriteBatch b2]
  (match (wal-open-writer backend st "000001.wal" (SyncAlways))
    [(tuple st1 (Err e)) (tuple st1 (Err e))]
    [(tuple st1 (Ok w0))
     (match (wal-append-batch backend st1 w0 b1)
       [(tuple st2 (Err e)) (tuple st2 (Err e))]
       [(tuple st2 (Ok w1))
        (match (wal-append-batch backend st2 w1 b2)
          [(tuple st3 (Err e)) (tuple st3 (Err e))]
          [(tuple st3 (Ok w2))
           (match (wal-close backend st3 w2)
             [(tuple st4 _)
              (wal-replay backend st4 "000001.wal" (RecoverTruncateTornTail))])])])]))
```

---

## 7. Testing & Verification Plan

1. **Framing unit tests (`tests/wal_framing.rs`):**
   - Empty records (`0 B`), small records (`1 B`, `100 B`), exact block boundary (`32,761 B`), 1..6 byte block-tail zero padding, and multi-block fragmented records (`100 KiB` spanning `First -> Middle -> Middle -> Last`).
   - Masked CRC32C test vectors cross-checked against LevelDB's reference formula.
2. **Corruption & recovery tests:**
   - Single-bit flip in mid-log record payload, header length, or type byte returns `WalCorruptChecksum` / `WalCorruptFraming` in both modes.
   - Trailing truncated header (1..6 B), truncated payload, or unclosed `WalFirst` returns `(Ok (tuple valid-records valid-offset))` under `RecoverTruncateTornTail` and `(Err ...)` under `RecoverStrict`.
   - `wal-truncate-to-valid` followed by new appends produces a valid, replayable log.
3. **Exhaustive crash-point simulation (RFC-77 `MemFS`):**
   - Append 5 `WriteBatch`es (including one > 64 KiB spanning 3 blocks) and run `memfs-replay-all-crash-points` verifying that every crashed image recovers a valid prefix of committed batches.
