# RFC-9: Minimal WASI Preview 1 File I/O (`fs--*` & `std/fs.wilo`)

- **Status:** Draft
- **Date:** 2026-12-18
- **Depends on:** RFC-7 (`docs/rfcs/rfc-7.md`), RFC-8 (`docs/rfcs/rfc-8.md`)
- **Target:** Opt-in WASI Preview 1 filesystem imports (reusing the existing 1-page scratch linear memory), low-level `fs--*` compiler built-ins, a thin pure-Wilo `std/fs.wilo` wrapper returning `Result`, and `--dir` forwarding in `wilo run`

---

## 1. Summary

Wilo currently imports only two WASI Preview 1 functions: `fd_write` (hardcoded to stdout) and `clock_time_get`. To build persistent CLI tools and storage engines (WALs, SSTables, COW B+Trees, manifests), Wilo needs sandboxed file I/O—including **positioned reads/writes (`pread`/`pwrite`)**, `fsync`, truncation, size queries, removal, and atomic rename.

RFC-9 adds:
1. **Opt-in WASI Preview 1 filesystem imports & shims** (`uses_fs` flag in `LoweredModule`, emitting zero extra imports for programs that do not call `fs--*`).
2. **Low-level `fs--*` built-ins** returning raw Wasm primitives (`i32`/`i64`/`bytes`) and recording the last WASI `errno` in a single `(global $g_fs_errno (mut i32))` so the compiler remains completely decoupled from `std/result.wilo`.
3. **`std/fs.wilo`:** A thin, idiomatic pure-Wilo wrapper providing `(defrecord File [^i32 fd])` and returning `(Result T i32)` (with named `IoError` helper predicates/constants) for every fallible operation.
4. **CLI forwarding:** `wilo run --dir <spec>` (repeatable) passed directly to `wasmtime run --dir <spec>`.

### Goals (Milestone 9)
- Preserve Wilo's **no linear-memory heap** invariant: reuse the existing 1-page (64 KiB) `(memory (export "memory") 1)` scratch buffer via chunked transfers (never growing linear memory and keeping `0..63` untouched for existing `print-char`/`print-i64`/`clock-ns` shims).
- Preserve WASI's capability-based sandbox: all paths are relative to preopened directories granted by the host (`--dir`). No ambient filesystem access.
- Provide `fs-pread` and `fs-pwrite` for offset-addressed page I/O without mutating a shared file offset.
- Provide `fs-sync`, `fs-truncate`, `fs-size`, `fs-remove`, and `fs-rename` for crash-safe durability and atomic manifest/compaction replacement.
- Keep existing non-FS `.wat` output byte-for-byte unchanged.

### Non-Goals (Deferred to Future RFCs)
- WASI Preview 2 (`wasi:filesystem` Component Model) or asynchronous I/O.
- Directory creation/listing (`mkdir`, `readdir`), symlinks, or file permissions/locking (`flock`).
- Buffered `Reader`/`Writer` streams or UTF-8 line readers (can be built in `std/` atop `fs-read`/`fs-write`).
- Standard input (`stdin`), CLI argument access (`args_get`), or environment variables (`environ_get`).
- Direct linear-memory `mmap`.

---

## 2. WASI Preview 1 Lowering & Scratch Memory Layout

### 2.1 Opt-in Imports
When `module.uses_fs` is `true`, emit the following `wasi_snapshot_preview1` imports alongside `fd_write` and `clock_time_get` (in `src/emit_wat/wat/wasi_fs_prelude.wat` / `fs_helpers.wat`):

- `path_open (param i32 i32 i32 i32 i32 i64 i64 i32 i32) (result i32)`
- `fd_close (param i32) (result i32)`
- `fd_read (param i32 i32 i32 i32) (result i32)`
- `fd_pread (param i32 i32 i32 i64 i32) (result i32)`
- `fd_pwrite (param i32 i32 i32 i64 i32) (result i32)`
- `fd_sync (param i32) (result i32)`
- `fd_filestat_get (param i32 i32) (result i32)`
- `fd_filestat_set_size (param i32 i64) (result i32)`
- `path_unlink_file (param i32 i32 i32) (result i32)`
- `path_rename (param i32 i32 i32 i32 i32 i32) (result i32)`

### 2.2 Scratch Linear Memory Layout (1 Page = 65,536 Bytes)
- `0..63`: Reserved for existing runtime shims (`iov`, `print-char`, `nwritten`, `clock-ns`, `print-i64`).
- `64..127`: 8-byte aligned `filestat` out-buffer (64 bytes in WASI Preview 1; file size `u64` is at offset `64 + 32 = 96`) and `fd` out-param (`64..67`).
- `128..65535`: 65,408-byte transfer buffer used for `4096`-aligned I/O chunks up to `61,440` bytes; for path operations (`path_open`, `path_unlink_file`, `path_rename`), `128..4223` (4,096 B) holds `path1` and `4224..8319` (4,096 B) holds `path2` (paths exceeding 4,096 UTF-8 bytes fail cleanly with `ENAMETOOLONG` (`37`)).
- **Preopened root directory:** Paths are resolved relative to preopened directory descriptor `fd = 3` (the first directory passed via `--dir=<host>::.`). Absolute paths or `..` escapes are rejected by WASI with `ENOTCAPABLE` (`76`) / `EPERM` (`63`).
- **Chunked `read`/`pread`/`write`/`pwrite`:**
  - `fs--write` / `fs--pwrite` loop over the `$bytes` GC array in chunks of up to `61,440` bytes, copying into scratch memory starting at `128`, invoking `fd_write` / `fd_pwrite`, and stopping immediately on non-zero `errno` (accumulating total bytes written). Short writes are retried automatically until all bytes are written or `errno != 0`.
  - `fs--read` / `fs--pread` allocate a `$bytes` buffer (up to requested `max-len`), loop calling `fd_read` / `fd_pread` in chunks of up to `61,440` bytes, copy received bytes into `$bytes`, stop on `nread == 0` (EOF) or `errno != 0`, and trim via `array.copy` if fewer than `max-len` bytes were read.

---

## 3. Low-Level Built-ins & Error Passing

Because `src/` must not hardcode knowledge of `std/result.wilo`, every `fs--*` built-in sets `(global $g_fs_errno (mut i32))` to `0` on success or the WASI Preview 1 `errno` (`u16` widened to `i32`) on failure. Users are expected to call `std/fs.wilo` rather than `fs--*` directly.

### Open Flag Bitmask (`flags : i32`)
- `1` (`O_READ`): request read rights (`FD_READ`, `FD_FILESTAT_GET`)
- `2` (`O_WRITE`): request write rights (`FD_WRITE`, `FD_SYNC`, `FD_FILESTAT_SET_SIZE`)
- `4` (`O_CREAT`): create if missing (`oflags::CREAT`)
- `8` (`O_TRUNC`): truncate existing file to 0 (`oflags::TRUNC`)
- `16` (`O_APPEND`): append on sequential writes (`fdflags::APPEND`)

### Compiler Built-ins (`src/typecheck/builtin.rs`)

| Built-in | Type | Semantics |
| :--- | :--- | :--- |
| `fs--last-errno` | `(fn [] i32)` | Returns last WASI `errno` (`0` = success) |
| `fs--open` | `(fn [str i32] i32)` | Opens relative `path` under preopen fd `3` with `flags`; returns `fd` or `-1` on error |
| `fs--close` | `(fn [i32] unit)` | Closes `fd`; sets `errno` |
| `fs--read` | `(fn [i32 i64] bytes)` | Reads up to `n` bytes sequentially (empty `bytes` on EOF or error) |
| `fs--write` | `(fn [i32 bytes] i64)` | Writes all bytes sequentially; returns bytes written |
| `fs--pread` | `(fn [i32 i64 i64] bytes)` | Reads up to `n` bytes starting at byte `offset` without moving cursor |
| `fs--pwrite` | `(fn [i32 i64 bytes] i64)` | Writes all bytes starting at byte `offset` without moving cursor |
| `fs--sync` | `(fn [i32] unit)` | Flushes data and metadata to storage (`fd_sync`) |
| `fs--size` | `(fn [i32] i64)` | Returns file size in bytes (or `-1` on error) |
| `fs--truncate` | `(fn [i32 i64] unit)` | Resizes file to `len` bytes |
| `fs--remove` | `(fn [str] unit)` | Unlinks file at relative `path` |
| `fs--rename` | `(fn [str str] unit)` | Atomically renames `old-path` to `new-path` |

---

## 4. `std/fs.wilo` Surface

Depends on `std/option.wilo` and `std/result.wilo`:

```clojure
(defrecord File [^i32 fd])
```

| Function | Type | Semantics |
| :--- | :--- | :--- |
| `fs-open` | `(fn [str i32] (Result File i32))` | Opens file with explicit flag bitmask (`1\|2\|4\|8\|16`) |
| `fs-open-read` | `(fn [str] (Result File i32))` | Opens read-only (`flags = 1`) |
| `fs-open-rw` | `(fn [str] (Result File i32))` | Opens read-write, creating if missing (`flags = 7`) |
| `fs-create` | `(fn [str] (Result File i32))` | Creates or truncates read-write (`flags = 15`) |
| `fs-close` | `(fn [File] (Result unit i32))` | Closes file descriptor |
| `fs-read` | `(fn [File i64] (Result bytes i32))` | Reads up to `n` bytes (`bytes-len == 0` signals EOF) |
| `fs-write` | `(fn [File bytes] (Result i64 i32))` | Writes `bytes` sequentially |
| `fs-pread` | `(fn [File i64 i64] (Result bytes i32))` | Positioned read `(file, offset, n)` |
| `fs-pwrite` | `(fn [File i64 bytes] (Result i64 i32))` | Positioned write `(file, offset, data)` |
| `fs-sync` | `(fn [File] (Result unit i32))` | Calls `fd_sync` |
| `fs-size` | `(fn [File] (Result i64 i32))` | Returns file length in bytes |
| `fs-truncate` | `(fn [File i64] (Result unit i32))` | Truncates/extends file to `len` |
| `fs-remove` | `(fn [str] (Result unit i32))` | Deletes file at `path` |
| `fs-rename` | `(fn [str str] (Result unit i32))` | Renames `old-path` to `new-path` |

*Error constants / helpers:* `fs-errno-noent?` (`44`), `fs-errno-exist?` (`20`), `fs-errno-acces?` (`2`), `fs-errno-notcapable?` (`76`) match standard WASI Preview 1 `errno` values.

---

## 5. CLI Changes (`src/main.rs`)

Add repeatable `--dir <spec>` parsing to `wilo run`:

```sh
wilo run --dir ./data::. std/option.wilo std/result.wilo std/fs.wilo app.wilo
```

Each `--dir <spec>` (or `--dir=<spec>`) is forwarded verbatim to `wasmtime run -W gc=y,function-references=y,tail-call=y --dir <spec> <tmp.wat>`.

---

## 6. Verification Strategy

1. **Zero-overhead check:** Confirm a program without `fs--*` emits **none** of the new WASI filesystem imports or `$g_fs_errno`.
2. **Integration tests (`tests/fs.rs`, using a temporary directory passed via `--dir <tmp>::.`):**
   - `fs-create` / `fs-pwrite` / `fs-sync` / `fs-close` / `fs-open-read` / `fs-pread` round-trip for small (16 B), page-sized (4 KiB), and multi-chunk (> 128 KiB, verifying chunked scratch-memory loops) payloads.
   - `fs-size`, `fs-truncate` (both shrink and zero-extending grow), EOF handling on `fs-read` / `fs-pread`.
   - `fs-rename` (including overwriting an existing target file atomically) and `fs-remove`.
   - Error reporting: opening a missing file returns `(Err errno)` with `fs-errno-noent? == true`; path traversal (`../escape`) returns `(Err errno)` (not a trap); invalid negative `offset`/`len` traps.
   - Verify `print-char`/`print-i64`/`println`/`clock-ns` continue to work alongside `fs-*` (scratch region `0..63` uncorrupted).
3. **CLI test:** `wilo run --dir <tmp>::.` executes `examples/fs_wal.wilo` (or `examples/fs.wilo`) end-to-end.
