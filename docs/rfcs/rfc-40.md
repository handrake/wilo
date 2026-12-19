# RFC-40: Ghost Trace and Filesystem Models (`GhostIO`, `GhostFS`) for Effectful WASI Programs

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-9 (`docs/rfcs/rfc-9.md`), RFC-13 (`docs/rfcs/rfc-13.md`), RFC-16 (`docs/rfcs/rfc-16.md`), RFC-37 (`docs/rfcs/rfc-37.md`)
- **Target:** Erased ghost effect models `GhostIO` (stdout byte trace) and `GhostFS` (sandboxed WASI Preview 1 filesystem with volatile vs. `fsync`-durable crash state) enabling formal verification of stdout framing, `Result` error-path safety, atomic `fs-rename`, and WAL crash consistency over RFC-9's `fs--*` / `std/fs.wilo`

---

## 1. Summary

Wilo programs interact with the outside world through a narrow, sandboxed WASI Preview 1 surface: stdout printing (`print-char`, `print-str`, `println`, `print-i64`, `print-f64`, `print-bool`) and RFC-9's capability-scoped file I/O (`fs--*` built-ins wrapped in `std/fs.wilo`). While pure computation is verified using mathematical functions and RFC-37 models, real systems software—WAL engines, crash-safe manifests, SSTable writers, and CLI tools—must also verify **side effects**:

- Does the WAL append and `fs-sync` **before** updating the manifest via atomic `fs-rename`?
- If the host crashes at any point between WASI calls, is every reachable on-disk state recoverable?
- If any `fs-*` call returns `(Err errno)`, does the program handle the failure cleanly without trapping or corrupting in-memory/on-disk invariants?
- Does a CLI/benchmark harness emit exact, well-framed stdout lines?

RFC-40 models these effects using **erased ghost state tokens**—**`GhostIO`** and **`GhostFS`**—threaded implicitly through effectful (non-`^pure`) functions during `src/verify/vcgen.rs` and completely erased before `src/lower/`. Runtime WASI calls and emitted `.wat` remain byte-for-byte unchanged.

### Goals
- Model stdout output via `GhostIO` (`io-trace : (Seq i32)`) so programs can specify exact protocol framing and output invariants.
- Model RFC-9's sandboxed WASI root (`fd = 3`) via `GhostFS` distinguishing **volatile** (`files`) and **crash-durable** (`durable`) storage, open file descriptors (`fds`), and `$g_fs_errno` (`last-errno`).
- Support crash-consistency proofs over `(crash-states fs)` covering `fs-pwrite`, `fs-sync`, `fs-truncate`, `fs-remove`, and atomic `fs-rename`.
- Force verification of all `(Err errno)` paths by modeling every fallible WASI call as nondeterministically succeeding or failing with an arbitrary non-zero WASI `errno`.

### Non-Goals
- Concurrent multi-process filesystem access or POSIX byte-range locks (`flock`).
- Modeling `clock-ns` monotonicity/wall-clock semantics beyond returning a non-negative `i64`.
- Changing runtime `std/fs.wilo` signatures to carry an explicit monadic `IO` token at runtime (ghost tokens are strictly compile-time).

---

## 2. Erased Ghost Effect Models (`GhostIO` and `GhostFS`)

### 2.1 Implicit Ghost State Threading
In `src/verify/vcgen.rs`, every function not annotated `^pure` (RFC-13/RFC-16) operates over two implicit ghost state variables accessible in `requires`, `ensures`, `invariant`, and `assert-by`:

- **`io-state : GhostIO`** (and `(old io-state)` in `ensures`)
- **`fs-state : GhostFS`** (and `(old fs-state)` in `ensures`)

Pure (`^pure`) functions cannot reference `io-state` or `fs-state` and are guaranteed to leave both unchanged. Both types are defined in `std/spec.wilo` and erased completely prior to `src/lower/`.

### 2.2 `GhostIO` (Stdout Trace)
```clojure
(defspec-record GhostIO
  [^((Seq i32)) stdout])
```
- Accessor shorthand `(io-trace)` returns `(stdout io-state)` (and `(old (io-trace))` in `ensures`).
- Each printing built-in appends its exact UTF-8 byte encoding to `stdout` without failing:
  - `(print-char c)` → `stdout' = (seq-concat stdout (utf8-encode-char c))`
  - `(print-str s)` → `stdout' = (seq-concat stdout @s)`
  - `(println s)` → `stdout' = (seq-push (seq-concat stdout @s) 10)` (`'\n'`)
  - `(print-i64 n)` → `stdout' = (seq-concat stdout (decimal-bytes n))`
  - `(print-bool b)` → appends `"true"` or `"false"` bytes.

### 2.3 `GhostFS` (Sandboxed WASI Filesystem + Crash Model)
`GhostFS` mirrors RFC-9's exact single-root WASI Preview 1 sandbox (`fd = 3`) and `$g_fs_errno` global:

```clojure
(defspec-record GhostFd
  [^str path
   ^i32 flags        ;; RFC-9 bitmask: 1=READ, 2=WRITE, 4=CREAT, 8=TRUNC, 16=APPEND
   ^int cursor
   ^bool open?])

(defspec-record GhostFS
  [^((Map str (Seq i32))) files      ;; current volatile (page-cache) contents
   ^((Map str (Seq i32))) durable    ;; guaranteed persisted bytes after fs-sync / atomic rename
   ^((Map i32 GhostFd)) fds          ;; active descriptor table (fd > 3)
   ^i32 last-errno])                 ;; models (global $g_fs_errno (mut i32))
```

- Helper spec accessors in `std/spec.wilo`:
  - `(fs-file fs path) -> (Option (Seq i32))` (`(map-get (files fs) path)`)
  - `(fs-durable fs path) -> (Option (Seq i32))` (`(map-get (durable fs) path)`)
  - `(fs-open? fs file) -> bool` (checks `file.fd` is present and `open?` in `(fds fs)`)
  - `(fs-valid-path? path) -> bool` (relative path, UTF-8 length `<= 4096`, no `..` escape—matching RFC-9 Section 2.2)

---

## 3. Axiomatized Contracts for `fs--*` and `std/fs.wilo`

Every fallible WASI operation is modeled **nondeterministically** in `src/verify/smt/`: the host may either succeed (`errno = 0`) or return a non-zero `errno`. Consequently, a caller can only assume the post-state transition inside the `(Ok ...)` branch of `match`!

| `std/fs.wilo` Call | Precondition VCs | `(Ok res)` Transition | `(Err e)` Transition (`e != 0`) |
| :--- | :--- | :--- | :--- |
| `fs-open path flags` | `true` | Allocates fresh `fd > 3` in `fds`; creates/truncates `files[path]` per `O_CREAT`/`O_TRUNC` | `files`, `durable`, `fds` unchanged |
| `fs-close f` | `true` | Marks `fds[f.fd].open? = false` | `files`, `durable` unchanged |
| `fs-pread f off n` | `0 <= off ∧ 0 <= n <= i32::MAX` | Requires open + `O_READ`; returns slice of `files[path]` at `[off, min(off+n, len))`; `cursor` unchanged | `files`, `durable`, `fds` unchanged |
| `fs-pwrite f off data` | `0 <= off ∧ 0 <= (bytes-len data)` | Requires open + `O_WRITE`; writes `@data` at `off` (zero-padding gap if `off > len`), `res = (bytes-len data)`, `cursor` unchanged | Conservative partial write: some prefix `0 <= k <= len(data)` may be written to volatile `files[path]` |
| `fs-read f n` / `fs-write f data` | Same bounds as `pread`/`pwrite` | Same as `pread`/`pwrite`, advancing `cursor` (or appending at `len` if `O_APPEND`) | Same conservative partial semantics |
| `fs-sync f` | `true` | Requires open + `O_WRITE`; commits **`durable[path] := files[path]`** | `durable` unchanged (still holds prior durable state) |
| `fs-size f` | `true` | Requires open; returns `(seq-len files[path])` | Unchanged |
| `fs-truncate f len` | `0 <= len` | Requires open + `O_WRITE`; truncates or zero-extends `files[path]` to `len` | `files`, `durable` unchanged |
| `fs-remove path` | `true` | Removes `path` from `files` | Unchanged |
| `fs-rename old new` | `true` | Atomically moves `files[old] -> files[new]` (overwriting `new`) and moves `durable[old] -> durable[new]` atomically on rename barrier | `files` and `durable` completely unchanged |

*(Note: `fs--*` low-level built-ins carry equivalent contracts updating `last-errno`, allowing `std/fs.wilo` itself to be verified directly against `fs--*`!)*

### 3.1 Crash-Consistency Semantics (`crash-states`)
Between `fs-sync` barriers, a sudden host crash may discard arbitrary unsynced writes while preserving all `fs-sync`-ed data. `std/spec.wilo` defines `(crash-consistent? fs disk)` stating that a candidate post-crash filesystem map `disk : (Map str (Seq i32))` agrees with every synced path or reflects an atomic subset of buffered writes:

- For any path `p` where `(= (fs-durable fs p) (fs-file fs p))`, every crash image `disk` satisfies `(= (map-get disk p) (fs-durable fs p))`.
- For any unsynced path `p`, `disk[p]` may be either `(fs-durable fs p)` or `(fs-file fs p)` (or a torn partial write for unsynced `fs-pwrite`).
- An atomic `fs-rename tmp target` after `(fs-sync tmp)` guarantees every post-crash `disk[target]` is **either** the complete previous `target` **or** the complete new `tmp`—never a half-written file!

---

## 4. Compiler & Verifier Architecture Changes

| Module | Changes |
| :--- | :--- |
| `std/spec.wilo` | Define ghost records `GhostIO`, `GhostFS`, `GhostFd`, `crash-consistent?`, and stdout/FS helper predicates. |
| `src/verify/vcgen.rs` | Thread implicit `io-state` and `fs-state` through effectful functions; emit WASI contract transitions (with nondeterministic `Ok`/`Err` branches) for `print-*` and `fs--*`. |
| `src/verify/smt/` | Encode `GhostIO` and `GhostFS` via RFC-37 `Seq`/`Map` sorts; register WASI host transition axioms under the built-in trust base (audited by RFC-41 `--audit-axioms`). |
| `std/fs.wilo` | Attach verified `requires`/`ensures` contracts to all 14 public `fs-*` functions. |
| `src/emit_wat/` | **No changes.** Zero runtime overhead and unchanged WASI imports. |

---

## 5. End-to-End Example

```clojure
;; Spec: a manifest file is valid iff its bytes equal a 4096-byte page with "WILO" magic
(defspec valid-manifest? [^((Option (Seq i32))) opt] -> bool
  (match opt
    [(None) false]
    [(Some bs) (and (= (seq-len bs) 4096)
                    (= (seq-slice bs 0 4) (be32-bytes 1464421455i32)))]))

;; Atomic crash-safe manifest commit: write tmp -> fs-sync -> close -> atomic fs-rename
(defn commit-manifest [^bytes page] -> (Result unit i32)
  (requires (and (= (bytes-len page) 4096)
                 (= (bytes-get-i32-be page 0) 1464421455i32)
                 (valid-manifest? (fs-durable fs-state "MANIFEST"))))
  (ensures [res]
    (and
      ;; Crash-safety invariant holds on BOTH (Ok _) and (Err _) paths!
      (forall [^((Map str (Seq i32))) disk]
        (==> (crash-consistent? fs-state disk)
             (valid-manifest? (map-get disk "MANIFEST"))))
      ;; On (Ok _), new durable MANIFEST equals @page and stdout reports OK
      (match res
        [(Ok _) (and (= (fs-durable fs-state "MANIFEST") (Some @page))
                     (= (io-trace) (seq-concat (old (io-trace)) @(bytes-from-str "COMMIT_OK\n"))))]
        [(Err _) (= (io-trace) (old (io-trace)))])))
  (match (fs-create "MANIFEST.tmp")
    [(Err e) (Err e)]
    [(Ok f)
     (match (fs-pwrite f 0 page)
       [(Err e) (do (fs-close f) (Err e))]
       [(Ok _)
        (match (fs-sync f)
          [(Err e) (do (fs-close f) (Err e))]
          [(Ok _)
           (match (fs-close f)
             [(Err e) (Err e)]
             [(Ok _)
              (match (fs-rename "MANIFEST.tmp" "MANIFEST")
                [(Err e) (Err e)]
                [(Ok _) (do (println "COMMIT_OK") (Ok nil))])])])])]))
```

If a developer accidentally omits `(fs-sync f)` before `fs-rename`, `wilo verify` immediately produces a concrete crash-state counterexample where `disk["MANIFEST"]` holds a torn/empty file!

---

## 6. Verification Strategy

1. **`GhostIO` tests (`tests/verify_io.rs`):**
   - Verify exact stdout framing across `print-str`, `println`, `print-i64`, `print-char`, and `print-bool`; reject mismatched newline or missing prefix with concrete trace diff.
   - Reject referencing `io-trace` or `fs-state` inside `^pure` functions.
2. **`GhostFS` & crash-consistency tests (`tests/verify_fs.rs`):**
   - Verify `std/fs.wilo` wrappers against `fs--*` + `last-errno`.
   - Verify `commit-manifest` (above) and a WAL append-then-checkpoint protocol; verify negative tests fail when `fs-sync` is omitted, when `fs-pwrite` is called on a read-only fd, or when `(Err e)` falls through to `(unreachable)`.
   - Verify negative offset/length arguments to `fs-pread`/`fs-pwrite`/`fs-truncate` are rejected statically.
3. **Zero-overhead check:** Confirm `.wat` emitted for `commit-manifest` has zero ghost symbols and runs identically under `wilo run --dir <tmp>::.`.
