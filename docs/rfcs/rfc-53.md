# RFC-53: Formally Verified WAT Runtime Shims and Linear-Memory Scratch Isolation

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-8 (`docs/rfcs/rfc-8.md`), RFC-11 (`docs/rfcs/rfc-11.md`), RFC-18 (`docs/rfcs/rfc-18.md`), RFC-21 (`docs/rfcs/rfc-21.md`), RFC-23 (`docs/rfcs/rfc-23.md`), RFC-52 (`docs/rfcs/rfc-52.md`)
- **Target:** Formal specifications and machine-checked proofs for all hand-written WAT runtime shims (`src/emit_wat/wat/*.wat`) and generated runtime helpers (`src/emit_wat/runtime.rs`), including linear-memory scratch isolation and safe WASI `fd_write` termination

---

## 1. Summary

Even with verified source code (Phases 1–5), verified lowering (RFC-51), and verified WAT emission of user functions (RFC-52), every compiled Wilo module links in a layer of **hand-written WAT runtime shims** under `src/emit_wat/wat/` and **template-generated runtime helpers** in `src/emit_wat/runtime.rs`. These functions perform low-level linear-memory I/O (`i32.store`, `i32.store8`, `i64.load`), UTF-8 byte-stream decoding, multi-byte little/big-endian packing, resizable mutable buffer management (`bytes-builder`), hashing, and array slicing/copying.

A single bug in these shims bypasses all high-level proofs. In fact, `docs/known-issues.md` already documents two real runtime-shim issues:
- **`#004` (open):** `$print_char`, `$print_i64`, and `$print_str` drop WASI `fd_write`'s returned `errno` and ignore `nwritten`, risking silent data loss on partial writes.
- **`#005` (spec-mismatch):** `$str_slice` slices by raw byte offsets without checking UTF-8 scalar-value boundaries, contradicting RFC-8's invariant that every `str` is valid UTF-8.

RFC-53 establishes formal specifications and automated WAT-level verification (building directly on `src/verify/tv_wat.rs` from RFC-52) for **every** hand-written and generated WAT runtime helper in Wilo, eliminating runtime shims as an unverified blind spot in the TCB.

### Goals
- Formally verify five critical safety and functional correctness domains across `src/emit_wat/wat/*.wat` and `src/emit_wat/runtime.rs`:
  1. **Linear-memory scratch-region disjointness & bounds** within the single 64 KiB page `[0..65536)`.
  2. **`$bytes_valid_utf8` exact equivalence to the RFC 3629 UTF-8 grammar** (and `$str_slice` UTF-8 boundary preservation aligning `#005`).
  3. **Overflow-free multi-byte bounds checks and freeze-once state-machine soundness** in `$bytes_*` and `$bytes_builder_*`.
  4. **`$hash_i64`, `$hash_str`, and `$hash_bytes` totality, determinism, and loop termination.**
  5. **Safe WASI `fd_write` short-write retry loop termination**, directly fixing `docs/known-issues.md` **#004**.
- Reuse `src/verify/tv_wat.rs` (RFC-52) and `src/verify/kernel.rs` (RFC-48/RFC-49) with zero external Rust crates (`Cargo.toml` stays `std`-only).
- Gate CI (`cargo test`) on re-verifying all WAT shims whenever any file in `src/emit_wat/wat/` or `src/emit_wat/runtime.rs` changes.

### Non-Goals (Deferred to Future RFCs)
- Proving cryptographic collision resistance of SplitMix64 or FNV-1a (RFC-11 explicitly uses deterministic non-cryptographic hashes).
- Verifying WASI host OS kernels (`wasmtime`'s implementation of `fd_write` and `clock_time_get`); WASI imports are modeled via explicit RFC-18/RFC-41 host axioms.

---

## 2. Inventory of Verified WAT Shims & Generated Helpers

| Source File | WAT Functions Covered | Key Proof Obligations |
| :--- | :--- | :--- |
| `src/emit_wat/wat/wasi_prelude.wat` | `$fd_write`, `$clock_time_get`, `(memory 1)` | Single 64 KiB page (`65536` bytes); WASI postcondition axioms |
| `src/emit_wat/wat/runtime_shims.wat` | `$write_all` (new), `$print_char`, `$print_i64`, `$clock_ns`, `$i32_to_char`, `$i32_abs`, `$i64_abs`, `$i32/i64_min/max` | Scratch disjointness, UTF-8 encoding of Unicode scalars, `i64::MIN` digit formatting (`20` bytes in `44..63`), `$write_all` termination |
| `src/emit_wat/wat/string_helpers.wat` | `$str_eq`, `$str_cmp`, `$str_byte_at`, `$str_concat`, `$str_slice`, `$print_str`, `$println` | Total order on unsigned bytes, no `i32` length overflow, chunk bounds `<= 65472`, UTF-8 boundary check (`#005`) |
| `src/emit_wat/wat/bytes_helpers.wat` | `$bytes_eq`, `$bytes_cmp`, `$bytes_get`, `$bytes_read_i32_le/be`, `$bytes_get_i32/i64_le/be`, `$bytes_slice`, `$bytes_concat`, `$bytes_valid_utf8` | Overflow-free bounds checks, exact LE/BE bit-level packing, RFC 3629 UTF-8 equivalence |
| `src/emit_wat/wat/bytes_builder_helpers.wat` | `$bytes_builder_new/with_capacity/zeroed`, `$bytes_builder_reserve`, `$bytes_builder_write_i32_le/be`, `$bytes_builder_len/get/set*/push*/freeze` | Capacity growth clamped to `2147483647`, freeze-once state machine (`$frozen: 0 -> 1`, `$buf -> null`), zero-copy iff `len == cap` |
| `src/emit_wat/wat/bytes_str_helpers.wat` | `$bytes_from_str`, `$bytes_to_str` | Exact byte copy; `$bytes_to_str` traps iff `!$bytes_valid_utf8(b)` |
| `src/emit_wat/runtime.rs` | `$hash_i64`, `$hash_str`, `$hash_bytes`, `$arr_*_{make,init,get,set,slice,concat,push,insert,remove}` | Totality, determinism, `Eq => hash Eq`, overflow-free `len + 1 <= 2147483647`, exact prefix/suffix `array.copy` ranges |

---

## 3. Formal Verification Obligations

### 3.1 Linear-Memory Scratch-Region Disjointness & Bounds (`[0..65536)`)

Wilo allocates **no heap objects** in linear memory—the single exported 64 KiB page `(memory (export "memory") 1)` is partitioned into fixed non-overlapping scratch regions:

| Byte Range | Size | Alignment | Owner / Purpose |
| :--- | :---: | :---: | :--- |
| `[0, 4)` (`0..3`) | 4 B | 4 B | WASI `iov.buf` pointer for `$fd_write` |
| `[4, 8)` (`4..7`) | 4 B | 4 B | WASI `iov.len` length for `$fd_write` |
| `[8, 12)` (`8..11`) | 4 B | 4 B | `$print_char` 1–4 byte UTF-8 encoded scalar scratch |
| `[12, 16)` (`12..15`) | 4 B | 4 B | WASI `nwritten` out-parameter for `$fd_write` |
| `[16, 24)` (`16..23`) | 8 B | 8 B | `$clock_ns` 64-bit monotonic timestamp out-parameter |
| `[32, 64)` (`32..63`) | 32 B | 8 B | `$print_i64` decimal digit buffer (written backwards from `64`) |
| `[64, 65536)` (`64..65535`) | 65,472 B | 8 B | `$print_str` chunk copy buffer (`chunk <= 65472`) |

**Proven VCs (`tv_wat.rs` + `BV32` solver/kernel):**
1. **Pairwise disjointness:** All seven half-open intervals `[lo_i, hi_i)` are pairwise disjoint and satisfy `0 <= lo_i < hi_i <= 65536`.
2. **Memory safety per shim:**
   - `$print_char`: writes only `8..8+len` with `1 <= len <= 4` (for all valid Unicode scalars `0 <= c <= 0x10FFFF`), plus `iov` (`0..7`) and `nwritten` (`12..15`).
   - `$print_i64`: even for `n = i64::MIN = -9223372036854775808` (where `0 - n` wraps to `u = 0x8000_0000_0000_0000` unsigned, yielding `19` decimal digits + `'-'` = `20` bytes), proves loop invariant `44 <= $pos <= 64` at every `i32.store8`, strictly inside `[32, 64)`!
   - `$print_str`: loop invariant `0 <= $chunk <= 65472` and `0 <= $i < $chunk` proves `64 <= 64 + $i < 65536` for every `i32.store8`, and `0 <= $off + $i < $len` for every `array.get_u $str`.
   - `$clock_ns`: writes/reads exclusively `[16, 24)` (8-byte aligned).

### 3.2 `$bytes_valid_utf8` Exact Equivalence to RFC 3629

`src/emit_wat/wat/bytes_helpers.wat` (lines 145–218) validates UTF-8 using compact unsigned-subtraction range tricks such as `(i32.le_u (i32.sub b0 0xc2) 0x1d)` and `(i32.gt_u (i32.sub b1 0xa0) 0x1f)`. `tv_wat.rs` lifts `$bytes_valid_utf8` into `BV32`/`BV8` VCs and proves **bidirectional equivalence** (`<=>`) against the canonical RFC 3629 §4 grammar:

- **1-byte:** `0x00..=0x7F`
- **2-byte:** `0xC2..=0xDF`, `0x80..=0xBF` (rejects overlongs `0xC0..=0xC1`)
- **3-byte:**
  - `0xE0`, `0xA0..=0xBF`, `0x80..=0xBF` (rejects overlong `< U+0800`)
  - `0xE1..=0xEC | 0xEE..=0xEF`, `0x80..=0xBF`, `0x80..=0xBF`
  - `0xED`, `0x80..=0x9F`, `0x80..=0xBF` (rejects UTF-16 surrogates `U+D800..=U+DFFF`)
- **4-byte:**
  - `0xF0`, `0x90..=0xBF`, `0x80..=0xBF`, `0x80..=0xBF` (rejects overlong `< U+10000`)
  - `0xF1..=0xF3`, `0x80..=0xBF` × 3
  - `0xF4`, `0x80..=0x8F`, `0x80..=0xBF` × 2 (rejects `> U+10FFFF`)

Loop termination is proven by strict variant `len - i` (`i` advances by `1`, `2`, `3`, or `4` only after confirming `len - i >= k`), proving **no OOB `array.get_u`** and **totality** (never traps).

*Alignment with `docs/known-issues.md` #005:* Under RFC-53, `$str_slice` adds the `O(1)` UTF-8 boundary check (`start < len => (s[start] & 0xC0) != 0x80` and `end < len => (s[end] & 0xC0) != 0x80`), enabling a machine-checked theorem: `valid_utf8(s) => valid_utf8($str_slice(s, start, end))`.

### 3.3 Overflow-Free Multi-Byte Bounds Checks & Freeze-Once State Machine

1. **No `i64` addition overflow in multi-byte reads/writes:**
   In `$bytes_get_i32_le/be`, `$bytes_get_i64_le/be`, and `$bytes_builder_set_i32/i64_le/be`, the guard:
   ```wat
   (i32.or (i64.lt_s $idx 0) (i64.gt_s $idx (i64.sub (i64.extend_i32_u $len) $width)))
   ```
   is proven via `BV64` arithmetic to be equivalent to `0 <= idx /\ idx + width <= len` over mathematical integers $\mathbb{Z}$ for **all** `idx : i64` (including `i64::MAX`, `i64::MIN`, and `len < width` where `len - width < 0`), guaranteeing `i32.wrap_i64($idx) + (width - 1) < $len <= 2147483647` with zero wrap-around.
2. **Capacity growth & invariant in `$bytes_builder_reserve`:**
   - Proves structural invariant `I(b)`:
     - `b.$frozen == 0 ==> b.$buf != null /\ 0 <= b.$len <= array.len(b.$buf) <= 2147483647`
     - `b.$frozen == 1 ==> b.$buf == null`
   - Proves `$new_cap` clamping (`max(16, cap << 1)`, raised to `$needed`, clamped to `2147483647`) never overflows `i64` or `i32::MAX` and preserves `buf[0..len]` byte-for-byte via `array.copy`.
3. **Freeze-once state machine (`$bytes_builder_freeze`):**
   - Proves every builder operation traps immediately when `b.$frozen != 0`.
   - Proves `$bytes_builder_freeze` transitions `b.$frozen` monotonically `0 -> 1`, clears `b.$buf = ref.null $bytes` (preventing post-freeze aliasing/retention), returns `arr` directly iff `n == array.len(arr)` (zero copy), and otherwise returns a freshly allocated `$bytes` of length `n` equal to `arr[0..n]`.

### 3.4 `$hash_i64`, `$hash_str`, `$hash_bytes` Totality & Determinism

For the generated hash functions in `src/emit_wat/runtime.rs`:
- **`$hash_i64`:** Pure straight-line `BV64` arithmetic (SplitMix64 finalizer); trivially total (zero traps, zero memory/heap accesses) and deterministic.
- **`$hash_str` / `$hash_bytes`:** Loop invariant `0 <= $i <= $len` with ranking function `$len - $i` proves termination in exactly `array.len(s)` steps, zero OOB `array.get_u` traps, and exact equality congruence:
  - `$str_eq(a, b) == 1 ==> $hash_str(a) == $hash_str(b)`
  - `$bytes_eq(a, b) == 1 ==> $hash_bytes(a) == $hash_bytes(b)`

### 3.5 Safe WASI `fd_write` Loop Termination (Fixing `docs/known-issues.md` `#004`)

To resolve `#004`, `$print_char`, `$print_i64`, and `$print_str` delegate stdout writes to a shared verified helper in `src/emit_wat/wat/runtime_shims.wat`:

```wat
  ;; Writes memory[ptr .. ptr+len) to WASI fd, retrying short writes safely.
  ;; Precondition: ptr >= 8 /\ ptr + len <= 65536 /\ disjoint([ptr, ptr+len), [0, 8) U [12, 16))
  (func $write_all (param $fd i32) (param $ptr i32) (param $len i32)
    (local $errno i32)
    (local $nw i32)
    (block $done
      (loop $retry
        (br_if $done (i32.eqz (local.get $len)))
        (i32.store (i32.const 0) (local.get $ptr))
        (i32.store (i32.const 4) (local.get $len))
        (local.set $errno
          (call $fd_write (local.get $fd) (i32.const 0) (i32.const 1) (i32.const 12)))
        (if (local.get $errno) (then (unreachable)))
        (local.set $nw (i32.load (i32.const 12)))
        (if (i32.or (i32.eqz (local.get $nw)) (i32.gt_u (local.get $nw) (local.get $len)))
          (then (unreachable)))
        (local.set $ptr (i32.add (local.get $ptr) (local.get $nw)))
        (local.set $len (i32.sub (local.get $len) (local.get $nw)))
        (br $retry))))
```

**Proven VCs for `$write_all`:**
1. **Strict termination:** Ranking function `$len : u32` strictly decreases on every non-trapping back-edge (`0 < $nw <= $len ==> $len' = $len - $nw < $len`), ruling out infinite loops on broken pipes or `nwritten == 0`.
2. **No silent data loss or OOB:** Traps via `unreachable` on `errno != 0`, `nwritten == 0`, or host-buggy `nwritten > $len`; loop invariant `$ptr + $len == $ptr_0 + $len_0 <= 65536` ensures every retry stays within the caller's scratch slice and never aliases `iov` (`0..7`) or `nwritten` (`12..15`).

---

## 4. Compiler Module Impacts

- **`src/emit_wat/wat/runtime_shims.wat` & `string_helpers.wat`:** Extract verified `$write_all` (resolving `#004`) and add the `O(1)` UTF-8 boundary check in `$str_slice` (resolving `#005`).
- **`src/verify/tv_wat.rs`:** Adds `verify_runtime_shims()` verifying all static `src/emit_wat/wat/*.wat` files and generated `src/emit_wat/runtime.rs` templates against their formal specs, invoked via `wilo verify --validate-wat` and dedicated unit tests.
- **`docs/known-issues.md`:** `#004` and `#005` move from `open` / `spec-mismatch` to `resolved` upon implementation.

---

## 5. End-to-End Example

Running the shim verification suite directly with kernel checking:

```sh
wilo verify --validate-wat --kernel-check --audit-axioms --runtime-shims
```

Output:

```text
[OK] runtime_shims.wat:       11 funcs verified (scratch isolation [0..65536), $write_all termination)
[OK] string_helpers.wat:       7 funcs verified (UTF-8 slice preservation, chunk <= 65472)
[OK] bytes_helpers.wat:       12 funcs verified (RFC 3629 UTF-8 <=> $bytes_valid_utf8, overflow-free LE/BE)
[OK] bytes_builder_helpers:   18 funcs verified (freeze-once state machine, cap <= 2147483647)
[OK] bytes_str_helpers.wat:    2 funcs verified (valid_utf8 guard on $bytes_to_str)
[OK] runtime.rs (hash/array): 12 templates verified (totality, hash congruence, OOB traps)
[AUDIT] 2 WASI host axioms: wasi.fd_write, wasi.clock_time_get (policy: wasi-only PASS)
```

---

## 6. Verification Strategy

1. **Automated shim verification tests (`tests/verify_shims.rs`):**
   - Runs `verify_runtime_shims()` over every embedded `include_str!("wat/*.wat")` and generated `runtime.rs` helper; checks proofs through `src/verify/kernel.rs` when `cvc5` is available and via cached `.wilo.proof` offline (RFC-50).
2. **Adversarial shim mutation tests (`tests/verify_shims.rs`):**
   - Mutate copies of the WAT shims to confirm the verifier catches:
     - Shifting `$print_char` scratch from `8` to `10` (overlapping `nwritten` at `12..15`).
     - Allowing surrogate `0xED 0xA0 0x80` in `$bytes_valid_utf8` (changing `0x1f` to `0x3f`).
     - Replacing `idx > len - 8` with `idx + 8 > len` in `$bytes_get_i64_le` (`i64::MAX` overflow).
     - Removing the `nwritten == 0` guard in `$write_all` (non-termination).
     - Omitting `b.$buf = ref.null $bytes` or `b.$frozen` check in `$bytes_builder_freeze`.
3. **Runtime conformance (`wasmtime`):**
   - Execute full `cargo test` (`tests/sequences.rs`, `tests/collections.rs`, `tests/strings.rs`) under `wasmtime run -W gc=y,function-references=y,tail-call=y`, including new tests for `i64::MIN` printing, `$str_slice` UTF-8 boundary trapping, and large multi-chunk `print-str` (> 65,472 bytes).
