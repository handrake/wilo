# RFC-72: Extended WASI Preview 1 Random-Access Storage I/O and Pure `StorageBackend` Abstraction (`std/storage.wilo`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-7 (`docs/rfcs/rfc-7.md`), RFC-8 (`docs/rfcs/rfc-8.md`), RFC-9 (`docs/rfcs/rfc-9.md`), RFC-54 (`docs/rfcs/rfc-54.md`)
- **Target:** Extended WASI Preview 1 storage primitives (`fd_datasync`, `fd_readdir`, directory sync) over the 1-page scratch buffer, typed `StorageError`/`FileHandle`/`FileStat` records, and a state-passing pure closure-record `(StorageBackend s)`

---

## 1. Summary

RFC-9 introduced minimal WASI Preview 1 file primitives (`fs--open`, `fs--pread`, `fs--pwrite`, `fs--sync`, `fs--rename`, `fs--remove`, `fs--size`, `fs--truncate`) over Wilo's single 64 KiB linear-memory scratch page. Building a crash-safe LSM storage engine (WAL, SSTables, MANIFEST, and crash-fault testing) requires three capabilities beyond RFC-9:

1. **Missing WASI Preview 1 durability & discovery syscalls:** `fd_datasync` (fast WAL flushes without unnecessary metadata sync), `fd_readdir` (discovering orphan `.sst`/`.wal` files on startup), and explicit directory `fd_sync` (making `path_rename` and new file creation durable across power loss).
2. **Typed `FileHandle`, `FileStat`, and `StorageError`:** Rich domain errors distinguishing missing files, short reads, permission denials, and corrupt metadata rather than raw WASI `i32` errnos.
3. **Pure state-passing `(StorageBackend s)`:** A record of closures abstracting every file and directory operation over an explicit backend state `s`. The WASI backend instantiates `s = unit` (which Wilo's compiler elides completely from Wasm params, results, and tuples!), while the pure in-memory virtual filesystem (`MemFS`, RFC-77) instantiates `s = MemFS` to run the exact same LSM code with zero OS side effects.

### Goals
- Preserve Wilo's **strict 1-page (64 KiB) linear-memory scratch buffer** invariant—never growing linear memory and never allocating a linear-memory heap.
- Preserve **zero-overhead monomorphization**: when `s = unit` (WASI), Wilo's unit-elision removes the state parameter and tuple wrapper at compile time.
- Expose chunked positional `pread`/`pwrite`, explicit `append`, `sync`, `datasync`, `stat`/`fstat`, `truncate`, `rename`, `unlink`, `list-dir`, and `sync-dir`.
- Provide reusable higher-level atomic helpers (`storage-pread-exact`, `storage-pread-view`, `storage-write-all-atomic`).
- Keep zero external Rust crates; extend only the opt-in `uses_fs` WASI shim from RFC-9.

### Non-Goals
- Asynchronous I/O, WASI Preview 2 component bindings, or memory-mapped files (`mmap`).
- Recursive directory creation (`mkdir -p`) or POSIX advisory file locks (`flock`).
- Buffered user-space page caches (handled purely by RFC-68 `Cache` in RFC-75).

---

## 2. Motivation for Functional KV/LSM/MemTable

In a purely immutable functional language without global mutable references or traits/typeclasses, storage layers face two tensions:
- **Testability vs. Real I/O:** An LSM engine must run against real WASI files in production, yet testing torn writes, power loss between `write` and `fsync`, or crashes during `CURRENT` rename against host OS disks is slow and nondeterministic.
- **State Purity:** Threading `(StorageBackend s)` and state `s` explicitly as `(tuple s (Result a StorageError))` keeps every WAL writer, SSTable builder, and Manifest manager a pure Wilo function. Under monomorphization, `(StorageBackend unit)` compiles directly to zero-overhead WASI calls, while `(StorageBackend MemFS)` compiles to pure persistent HAMT updates.

---

## 3. Extended WASI Preview 1 Lowering & Scratch Layout

### 3.1 Additional Opt-in WASI Imports
When `module.uses_fs` is `true`, extend RFC-9's `wasi_snapshot_preview1` imports with:

- `fd_datasync (param i32) (result i32)`
- `fd_readdir (param i32 i32 i32 i64 i32) (result i32)`

### 3.2 1-Page Scratch Linear Memory Layout (65,536 Bytes)
Reuses RFC-9's exact partitioning without growing linear memory:

| Byte Range | Size | Purpose |
| :--- | :--- | :--- |
| `0..63` | 64 B | Existing runtime shims (`iov`, `print-char`, `nwritten`, `clock-ns`, `print-i64`) |
| `64..127` | 64 B | 8-byte aligned `filestat` out-buffer (`filetype` @ `+16`, `size` @ `+32`, `mtim` @ `+48`), `fd` out-param (`64..67`), or `fd_readdir` `bufused` (`64..67`) |
| `128..65535` | 65,408 B | Chunked I/O transfer buffer (4 KiB-aligned chunks up to `61,440` B for `pread`/`pwrite`/`append`; `fd_readdir` dirent buffer; or `path1` `128..4223` + `path2` `4224..8319`) |

### 3.3 New Low-Level Compiler Built-ins (`src/typecheck/builtin.rs`)
Continuing RFC-9's `fs--*` convention (error reported via `$g_fs_errno`):

| Built-in | Type | Semantics |
| :--- | :--- | :--- |
| `fs--datasync` | `(fn [i32] unit)` | Calls `fd_datasync(fd)` (flushes data without mandatory inode metadata sync) |
| `fs--sync-dir` | `(fn [] unit)` | Calls `fd_sync(3)` on the preopened root directory descriptor `fd = 3` |
| `fs--fstat` | `(fn [i32] (tuple i64 i32 i64))` | Calls `fd_filestat_get`; returns `(size, filetype, mtime_ns)` |
| `fs--readdir-chunk` | `(fn [i32 i64] (tuple bytes i64))` | Calls `fd_readdir(fd, 128, 61440, cookie, 64)`; returns raw dirent bytes and `bufused` |

`fs--readdir-chunk` allows `std/storage.wilo` to parse WASI Preview 1's 24-byte `dirent` records (`d_next: u64`, `d_ino: u64`, `d_namlen: u32`, `d_type: u8`, 3 B pad, followed by UTF-8 name bytes) purely in Wilo using RFC-8 `bytes-get-i64-le`/`bytes-get-i32-le`, looping with updated `d_next` cookies until `bufused < 61440`.

---

## 4. WasmGC Data Structures & Public API (`std/storage.wilo`)

Requires `std/option.wilo`, `std/result.wilo`, `std/vec.wilo`, `std/fs.wilo`, and `std/bytes_view.wilo` (RFC-54).

```clojure
(deftype StorageError
  (IoNotFound str)
  (IoAlreadyExists str)
  (IoPermissionDenied str)
  (IoInvalidArg str)
  (IoShortRead i64 i64)    ;; (expected, actual)
  (IoCorrupt str)
  (IoErrno i32))

(deftype OpenMode
  (OpenReadOnly)           ;; O_READ
  (OpenWriteCreateTrunc)   ;; O_WRITE | O_CREAT | O_TRUNC
  (OpenWriteAppend)        ;; O_WRITE | O_CREAT | O_APPEND
  (OpenReadWriteCreate))   ;; O_READ | O_WRITE | O_CREAT

(defrecord FileHandle
  [^i64 id
   ^str path
   ^OpenMode mode])

(defrecord FileStat
  [^i64 size
   ^bool is-dir
   ^i64 mtime-ns])

(defrecord StorageBackend [s]
  [^(fn [s str OpenMode] (tuple s (Result FileHandle StorageError))) open
   ^(fn [s FileHandle] (tuple s (Result unit StorageError))) close
   ^(fn [s FileHandle i64 i64] (tuple s (Result bytes StorageError))) pread
   ^(fn [s FileHandle i64 bytes] (tuple s (Result i64 StorageError))) pwrite
   ^(fn [s FileHandle bytes] (tuple s (Result i64 StorageError))) append
   ^(fn [s FileHandle] (tuple s (Result unit StorageError))) sync
   ^(fn [s FileHandle] (tuple s (Result unit StorageError))) datasync
   ^(fn [s str] (tuple s (Result FileStat StorageError))) stat
   ^(fn [s FileHandle] (tuple s (Result FileStat StorageError))) fstat
   ^(fn [s FileHandle i64] (tuple s (Result unit StorageError))) truncate
   ^(fn [s str str] (tuple s (Result unit StorageError))) rename
   ^(fn [s str] (tuple s (Result unit StorageError))) unlink
   ^(fn [s str] (tuple s (Result (Vec str) StorageError))) list-dir
   ^(fn [s str] (tuple s (Result unit StorageError))) sync-dir])
```

### Public Functions

| Function | Signature | Semantics |
| :--- | :--- | :--- |
| `storage-wasi-backend` | `(fn [] (StorageBackend unit))` | Constructs the WASI Preview 1 backend backed by `fs--*` primitives |
| `storage-open` | `(fn [(StorageBackend s) s str OpenMode] (tuple s (Result FileHandle StorageError)))` | Opens relative `path` under capability root with `OpenMode` |
| `storage-close` | `(fn [(StorageBackend s) s FileHandle] (tuple s (Result unit StorageError)))` | Closes `FileHandle` |
| `storage-pread` | `(fn [(StorageBackend s) s FileHandle i64 i64] (tuple s (Result bytes StorageError)))` | Reads up to `len` bytes starting at `offset` (short read on EOF) |
| `storage-pread-exact` | `(fn [(StorageBackend s) s FileHandle i64 i64] (tuple s (Result bytes StorageError)))` | Reads exact `len` bytes at `offset` or returns `(Err (IoShortRead len actual))` |
| `storage-pread-view` | `(fn [(StorageBackend s) s FileHandle i64 i64] (tuple s (Result BytesView StorageError)))` | Reads exact `len` bytes and wraps as an RFC-54 `BytesView` |
| `storage-pwrite` | `(fn [(StorageBackend s) s FileHandle i64 bytes] (tuple s (Result i64 StorageError)))` | Positional write starting at `offset`; retries short writes |
| `storage-append` | `(fn [(StorageBackend s) s FileHandle bytes] (tuple s (Result i64 StorageError)))` | Appends full `bytes` payload to end of file |
| `storage-sync` | `(fn [(StorageBackend s) s FileHandle] (tuple s (Result unit StorageError)))` | Full file data + metadata durability barrier (`fd_sync`) |
| `storage-datasync` | `(fn [(StorageBackend s) s FileHandle] (tuple s (Result unit StorageError)))` | Data-only durability barrier (`fd_datasync`) |
| `storage-stat` | `(fn [(StorageBackend s) s str] (tuple s (Result FileStat StorageError)))` | Queries size, type, and mtime for `path` |
| `storage-fstat` | `(fn [(StorageBackend s) s FileHandle] (tuple s (Result FileStat StorageError)))` | Queries `FileStat` on an open handle |
| `storage-truncate` | `(fn [(StorageBackend s) s FileHandle i64] (tuple s (Result unit StorageError)))` | Resizes file to `new-len` bytes |
| `storage-rename` | `(fn [(StorageBackend s) s str str] (tuple s (Result unit StorageError)))` | Atomically renames `old-path` to `new-path` (overwriting target) |
| `storage-unlink` | `(fn [(StorageBackend s) s str] (tuple s (Result unit StorageError)))` | Removes file at `path` |
| `storage-list-dir` | `(fn [(StorageBackend s) s str] (tuple s (Result (Vec str) StorageError)))` | Lists relative entry names in `dir` (excluding `"."` and `".."`) |
| `storage-sync-dir` | `(fn [(StorageBackend s) s str] (tuple s (Result unit StorageError)))` | Flushes directory metadata to durable storage |
| `storage-read-file` | `(fn [(StorageBackend s) s str] (tuple s (Result bytes StorageError)))` | Opens, stats, reads entire file, and closes handle |
| `storage-write-all-atomic` | `(fn [(StorageBackend s) s str str bytes] (tuple s (Result unit StorageError)))` | Writes `tmp-path`, `sync`, `close`, `rename` to `dst-path`, and `sync-dir` |
| `storage-exists?` | `(fn [(StorageBackend s) s str] (tuple s bool))` | Returns `true` iff `storage-stat` succeeds |

Internal helpers follow the `storage--*` convention (`storage--map-errno`, `storage--parse-dirents`, `storage--open-flags`).

---

## 5. Crash-Safety & Pure-Functional Invariants

1. **Explicit Durability Boundaries:** Calling `storage-append` or `storage-pwrite` does **not** guarantee persistence until `storage-datasync` or `storage-sync` succeeds; `storage-rename` is not guaranteed persistent across power loss until `storage-sync-dir` succeeds. `storage-write-all-atomic` enforces the full 5-step crash-safe sequence.
2. **No Ambient Mutability:** `StorageBackend` stores only unboxed WasmGC closure references (`$clo_N`). Because `s` is threaded explicitly, callers never share hidden mutable filesystem state.
3. **Zero-Cost Unit Elision:** When monomorphized at `s = unit`, Wilo elides every `unit` argument and tuple slot, yielding direct calls to the WASI `fs--*` helpers.
4. **Strict Capability Sandboxing:** Paths beginning with `/` or traversing `..` are rejected cleanly with `(Err (IoPermissionDenied path))` by both WASI (`ENOTCAPABLE`) and `MemFS`.
5. **Chunked Transfer Fidelity:** Reads and writes exceeding `61,440` bytes automatically loop over 4 KiB-aligned scratch slices without touching linear memory `0..127`.

---

## 6. Example Usage

```clojure
;; Polymorphic over any (StorageBackend s): works on WASI (s = unit) and MemFS (s = MemFS)
(defn write-and-verify [backend st ^str path ^bytes payload]
  (match (storage-write-all-atomic backend st (str-concat path ".tmp") path payload)
    [(tuple st1 (Err e)) (tuple st1 (Err e))]
    [(tuple st1 (Ok _))
     (match (storage-open backend st1 path (OpenReadOnly))
       [(tuple st2 (Err e)) (tuple st2 (Err e))]
       [(tuple st2 (Ok h))
        (match (storage-pread-exact backend st2 h 0 (bytes-len payload))
          [(tuple st3 res)
           (match (storage-close backend st3 h)
             [(tuple st4 _) (tuple st4 res)])])])]))
```

---

## 7. Testing & Verification Plan

1. **Zero-overhead WAT audit:** Programs not importing `std/storage.wilo` emit zero `fd_datasync` / `fd_readdir` imports.
2. **WASI integration tests (`tests/storage_wasi.rs`):**
   - Chunked `storage-pwrite` / `storage-pread-exact` across `0 B`, `4 KiB`, `61,440 B`, and `256 KiB` boundaries.
   - `storage-pread-exact` returning `(Err (IoShortRead ...))` past EOF.
   - `storage-list-dir` over 0, 10, and 500+ entries (verifying multi-chunk `fd_readdir` cookie continuation).
   - `storage-write-all-atomic` overwriting an existing file and verifying `storage-datasync` / `storage-sync-dir`.
   - Path-escape (`../outside`) returning `(Err (IoPermissionDenied ...))` without trapping.
3. **Polymorphic parity suite:** Run the exact same `std/storage.wilo` contract tests against both `storage-wasi-backend` (`s = unit`) and `memfs-backend` (`s = MemFS`, RFC-77).
