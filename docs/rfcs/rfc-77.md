# RFC-77: Pure In-Memory Virtual Filesystem (`std/memfs.wilo`) and Deterministic Crash-Fault Simulator

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-11 (`docs/rfcs/rfc-11.md`), RFC-54 (`docs/rfcs/rfc-54.md`), RFC-72 (`docs/rfcs/rfc-72.md`), RFC-73 (`docs/rfcs/rfc-73.md`), RFC-76 (`docs/rfcs/rfc-76.md`)
- **Target:** Purely immutable in-memory virtual filesystem (`MemFS`) implementing RFC-72 `(StorageBackend MemFS)` with separated durable vs. unflushed state and deterministic power-loss / torn-write fault injection

---

## 1. Summary

Storage engines fail in subtle ways on power loss: missing an `fsync` on a newly written `.sst` file, forgetting `sync-dir` after renaming `CURRENT.tmp` to `CURRENT`, or panicking when a WAL record is torn 5 bytes into its 7-byte header. Testing these failure modes on real host filesystems requires kernel fault-injection frameworks (`dm-flakey`, QEMU power-cuts) and is slow, flaky, and platform-dependent.

Because RFC-72 abstracts all storage I/O behind the pure state-passing closure record `(StorageBackend s)`, Wilo can test the **exact production WAL (RFC-73), SSTable (RFC-75), and Manifest (RFC-76) code** against a purely immutable in-memory filesystem **`MemFS`** inside ordinary `wasmtime` tests:
- **`MemFS`** explicitly separates **`durable` (on-platter) state** from **`visible` (dirty page-cache) state** and retains an **ordered `pending-ops` journal** of every unsynced write, append, truncate, rename, and unlink.
- **Deterministic Crash Operators** (`memfs-crash-drop-unsynced`, `memfs-crash-torn-write`, `memfs-crash-reorder`, `memfs-corrupt-byte`) are pure functions `MemFS -> MemFS` that produce exact post-crash disk images without mutating the original `MemFS`!
- **`memfs-replay-all-crash-points`** exhaustively explores every unsynced state, partial torn write, and directory-sync gap across an entire workload, verifying recovery invariants deterministically with zero host filesystem side effects.

### Goals
- Implement 100% of RFC-72's `(StorageBackend MemFS)` contract faithfully, including capability path validation, `OpenMode` semantics, `pread`/`pwrite`/`append`, `truncate`, `rename`, `unlink`, `list-dir`, `sync`, `datasync`, and `sync-dir`.
- Faithfully model POSIX/WASI crash semantics: file data is durable only after `sync`/`datasync`; file creation, `rename`, and `unlink` directory entries are durable only after `sync-dir` (when `strict-dir-sync` is enabled).
- Make every filesystem state an immutable WasmGC value backed by RFC-11 persistent HAMT `HashMap` and RFC-6 persistent `Vec`, enabling `O(1)` checkpoint capture after every operation.
- Support deterministic torn writes, out-of-order dirty writeback, and targeted bitrot injection.

### Non-Goals
- Subdirectory hierarchies beyond flat relative paths inside the sandbox root (matches RFC-72's flat DB directory model; nested directories can be added later).
- Simulating I/O latency, disk bandwidth, or multi-process file locking.

---

## 2. Motivation for Functional KV/LSM/MemTable

Functional programming gives Wilo a superpower that imperative storage engines struggle to achieve: **time-traveling crash verification**.
1. **Zero Mocking, Same Compiled Code:** `std/wal.wilo`, `std/sstable.wilo`, and `std/manifest.wilo` never branch on "test mode." Monomorphization instantiates the identical algorithms for `(StorageBackend unit)` (WASI) and `(StorageBackend MemFS)`.
2. **Cheap Persistent Checkpoints:** Recording a `(Vec MemFS)` trace of 500 storage operations shares unchanged file `bytes` buffers across all 500 snapshots via RFC-11's HAMT `HashMap`.
3. **100% Reproducible CI:** No temp directories, no OS page-cache differences between macOS APFS and Linux ext4, and zero flakiness—any failing crash point is completely described by `(step-index, op-index, torn-bytes)`.

---

## 3. WasmGC Data Structures & Crash-Model Semantics

### 3.1 Two-Tier Durability Model
Every mutating `StorageBackend` operation updates `visible` immediately (so subsequent reads see normal read-your-writes semantics) and appends a `PendingOp` to `pending-ops`, leaving `durable` untouched until an explicit sync barrier:

| Operation | Effect on `visible` | Effect on `pending-ops` | Effect on `durable` |
| :--- | :--- | :--- | :--- |
| `open(..., Create/Trunc)` | Creates/truncates entry | Appends `OpCreate` / `OpTruncate` | None until `sync` + `sync-dir` |
| `pwrite` / `append` | Updates file bytes | Appends `OpWrite` / `OpAppend` | None until `sync` / `datasync` |
| `truncate` | Resizes file bytes | Appends `OpTruncate` | None until `sync` / `datasync` |
| `rename` / `unlink` | Moves / removes entry | Appends `OpRename` / `OpUnlink` | None until `sync-dir` |
| `sync(h)` / `datasync(h)` | Unchanged | Commits & removes data ops for `h.path` | Updates `durable[h.path]` (if file already exists in `durable`, or creates if `!strict-dir-sync`) |
| `sync-dir(_)` | Unchanged | Commits & removes dir ops (`OpCreate`, `OpRename`, `OpUnlink`) | Updates `durable` directory entries |

### 3.2 WasmGC Data Structures (`std/memfs.wilo`)

```clojure
(defrecord MemFile
  [^bytes content
   ^i64 mtime-ns
   ^bool created-durable])   ;; true once directory entry was committed by sync-dir

(deftype PendingOp
  (OpCreate str)
  (OpWrite str i64 bytes)    ;; (path, offset, data)
  (OpAppend str bytes)       ;; (path, data)
  (OpTruncate str i64)       ;; (path, new-len)
  (OpRename str str)         ;; (old-path, new-path)
  (OpUnlink str))

(defrecord OpenFdEntry
  [^i64 id
   ^str path
   ^OpenMode mode
   ^i64 cursor])

(defrecord CrashConfig
  [^bool strict-dir-sync     ;; true: require sync-dir for create/rename/unlink durability
   ^bool test-torn-headers   ;; test partial prefixes 1..16 bytes on every OpWrite/OpAppend
   ^bool test-torn-payloads  ;; test mid-payload prefixes stepped by torn-step-bytes
   ^i64 torn-step-bytes])    ;; default 512 (sector granularity)

(defrecord MemFS
  [^(HashMap str MemFile) visible
   ^(HashMap str MemFile) durable
   ^(Vec PendingOp) pending-ops
   ^(HashMap i64 OpenFdEntry) open-fds
   ^i64 next-fd
   ^i64 logical-clock        ;; deterministic monotonic counter for mtime-ns
   ^CrashConfig config
   ^bool record-trace
   ^(Vec MemFS) trace])      ;; optional automatic checkpoint trace of every write/sync

(defrecord CrashFailure
  [^i64 step-index
   ^i64 op-index
   ^i64 torn-bytes
   ^str reason
   ^MemFS crashed-fs])

(defrecord CrashReport
  [^i64 states-tested
   ^(Option CrashFailure) first-failure])
```

---

## 4. Complete Public API & Type Signatures (`std/memfs.wilo`)

Requires `std/option.wilo`, `std/result.wilo`, `std/vec.wilo`, `std/hashmap.wilo` (RFC-11), `std/bytes_view.wilo` (RFC-54), and `std/storage.wilo` (RFC-72).

### Virtual Filesystem Construction & Inspection

| Function | Signature | Semantics |
| :--- | :--- | :--- |
| `memfs-crash-config-default` | `(fn [] CrashConfig)` | `strict-dir-sync = true`, `test-torn-headers = true`, `test-torn-payloads = true`, `torn-step-bytes = 512` |
| `memfs-new` | `(fn [] MemFS)` | Creates empty `MemFS` with default `CrashConfig` (`record-trace = false`) |
| `memfs-new-with-trace` | `(fn [CrashConfig] MemFS)` | Creates `MemFS` recording a snapshot in `trace` after every mutating/sync op |
| `memfs-backend` | `(fn [] (StorageBackend MemFS))` | Returns RFC-72 `StorageBackend` closures operating purely on `MemFS` |
| `memfs-read-visible` | `(fn [MemFS str] (Option bytes))` | Inspects current page-cache contents of `path` |
| `memfs-read-durable` | `(fn [MemFS str] (Option bytes))` | Inspects committed on-platter contents of `path` |
| `memfs-pending-count` | `(fn [MemFS] i64)` | Returns number of uncommitted `PendingOp`s |
| `memfs-trace` | `(fn [MemFS] (Vec MemFS))` | Returns recorded state snapshots for exhaustive crash replay |

### Deterministic Crash-Fault & Bitrot Injection

| Function | Signature | Semantics |
| :--- | :--- | :--- |
| `memfs-crash-drop-unsynced` | `(fn [MemFS] MemFS)` | Sudden power loss: discards `visible`, `open-fds`, and `pending-ops`, setting `visible = durable` |
| `memfs-crash-torn-write` | `(fn [MemFS i64 i64 (Option i32)] MemFS)` | Applies `pending-ops[0..op-idx)` to `durable`, writes only the first `prefix-bytes` of `pending-ops[op-idx]` (optionally corrupting its final byte), and drops all later ops |
| `memfs-crash-reorder` | `(fn [MemFS i64] MemFS)` | Uses deterministic PRNG `seed` to flush an arbitrary dependency-respecting subset of unsynced `pending-ops` before dropping the rest |
| `memfs-corrupt-byte` | `(fn [MemFS str i64 i32] MemFS)` | XORs byte at `offset` in both `visible` and `durable` with `mask` (tests CRC32C bitrot detection in RFC-73 & RFC-75) |
| `memfs-replay-all-crash-points` | `(fn [(Vec MemFS) CrashConfig (fn [MemFS] (Result unit str))] CrashReport)` | Generates drop-unsynced + torn-write crash images for every snapshot in `trace`, invokes recovery checker on each, and stops at first failure (or reports total states passed) |

Internal helpers follow `memfs--*`: `memfs--validate-path`, `memfs--apply-op`, `memfs--apply-op-torn`, `memfs--splice-bytes`, `memfs--maybe-record`.

---

## 5. Crash-Safety & Pure-Functional Invariants

1. **Zero Mutation / Persistent Time Travel:** Calling `memfs-crash-drop-unsynced` or `memfs-crash-torn-write` on a `MemFS` never modifies the input `MemFS`; a test can spawn 1,000 divergent crash timelines from a single recorded workload trace.
2. **Exact WASI Error Parity:** Invalid paths (`""`, `"/abs"`, `"../escape"`), missing files, reading a write-only handle, or writing a read-only handle return the exact same `StorageError` variants (`IoNotFound`, `IoPermissionDenied`, `IoInvalidArg`) as `storage-wasi-backend` (RFC-72).
3. **Closed File Descriptors After Crash:** Every `memfs-crash-*` operator clears `open-fds` (modeling process restart after power loss), guaranteeing recovery code must cleanly reopen all files from `CURRENT` / directory listing.
4. **No Ambient Entropy:** `logical-clock` increments strictly by `+1` per operation, and `memfs-crash-reorder` uses a pure SplitMix64 generator seeded explicitly by the caller.

---

## 6. Example Usage

```clojure
;; Exhaustively verify Manifest + WAL crash recovery across every write and torn prefix
(defn verify-manifest-crash-safety []
  (let [backend (memfs-backend)
        cfg (memfs-crash-config-default)
        fs0 (memfs-new-with-trace cfg)]
    (match (manifest-init backend fs0 4 256)
      [(tuple _ (Err _)) (CrashReport 0 (None))]
      [(tuple fs1 (Ok vs0))
       (match (manifest-log-and-apply backend fs1 vs0 (sample-flush-edit 1))
         [(tuple _ (Err _)) (CrashReport 0 (None))]
         [(tuple fs2 (Ok vs1))
          (match (manifest-rollover backend fs2 vs1)
            [(tuple fs3 (Ok _vs2))
             (memfs-replay-all-crash-points
               (memfs-trace fs3)
               cfg
               (fn [crashed-fs]
                 (match (manifest-open backend crashed-fs 4)
                   [(tuple _ (Ok recovered))
                    (if (>= (get (get recovered current) last-seqno) 0)
                      (Ok nil)
                      (Err "negative seqno after recovery"))]
                   [(tuple _ (Err _))
                    (Err "manifest-open failed on crashed image")])))]
            [(tuple _ (Err _)) (CrashReport 0 (None))])])])))
```

---

## 7. Testing & Verification Plan

1. **Backend parity tests (`tests/memfs_parity.rs`):**
   - Execute the RFC-72 `StorageBackend` compliance suite against `memfs-backend` and assert identical results and `StorageError` variants as `storage-wasi-backend`.
2. **Crash semantics unit tests (`tests/memfs_crash.rs`):**
   - Write without `sync` -> `memfs-crash-drop-unsynced` reverts file to prior durable content.
   - Write + `sync` without `sync-dir` on a newly created file under `strict-dir-sync = true` -> file disappears on crash; after `sync-dir` -> file persists.
   - `rename("CURRENT.tmp", "CURRENT")` without `sync-dir` -> `CURRENT` reverts on crash; after `sync-dir` -> new `CURRENT` persists.
   - `memfs-crash-torn-write` produces exact prefix lengths (`0 B`, `3 B`, `7 B`, `512 B`, `len - 1 B`) and optional corrupted trailing byte.
3. **End-to-end Phase 4 crash-fault suite:**
   - Run `memfs-replay-all-crash-points` over:
     - Multi-block RFC-73 WAL `WriteBatch` appends (verifying prefix recovery and torn-tail truncation).
     - RFC-75 `sstable-build` atomic temp-file + rename sequences.
     - RFC-76 `manifest-init` -> `manifest-log-and-apply` -> `manifest-rollover` sequences.
   - Assert `first-failure == None` and `states-tested > 200` inside `wasmtime` with zero host disk I/O.
