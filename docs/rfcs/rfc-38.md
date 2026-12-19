# RFC-38: Typestate and Content Verification for Freeze-on-Exit `bytes-builder`

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-8 (`docs/rfcs/rfc-8.md`), RFC-18 (`docs/rfcs/rfc-18.md`), RFC-23 (`docs/rfcs/rfc-23.md`), RFC-37 (`docs/rfcs/rfc-37.md`)
- **Target:** Dedicated typestate and byte-content verification pass (`src/verify/typestate.rs`) statically proving trap-freedom (no post-freeze or out-of-bounds traps), zero-copy freeze guarantees, and exact byte-level serialization contracts for RFC-8's monomorphic `bytes-builder` without a general borrow checker

---

## 1. Summary

RFC-8 introduced `bytes-builder` as a monomorphic, single-use mutable byte buffer finalized into an immutable `bytes` value via `bytes-builder-freeze`. At runtime, `bytes-builder` enforces safety by trapping (`unreachable`) on any post-freeze access or out-of-bounds read/write, and achieves zero-copy freezing only when `len == capacity` at the moment of `bytes-builder-freeze`.

Because `bytes-builder` is **monomorphic** and designed for scoped, freeze-on-exit binary construction (4 KiB storage pages, WAL records, wire headers, Bloom filters), we can verify its full lifecycle and exact byte contents **statically** without adding lifetimes, separation logic, or a Rust-style borrow checker to Wilo.

RFC-38 introduces `src/verify/typestate.rs`, a lightweight flow-sensitive verifier pass over typed functions that tracks every `bytes-builder` binding through two states—`Active(len, cap, content)` and `Frozen`—and lowers every `bytes-builder-*` mutation into pure `(Seq i32)` updates for the SMT solver.

### Goals
- Statically prove **absence of post-freeze traps** (including double-freeze) across sequential code, branches, helper calls, and loops.
- Statically prove **absence of out-of-bounds traps** for every `bytes-builder-get`, `bytes-builder-set*`, `bytes-builder-push*`, and `bytes-builder-with-capacity` / `zeroed` call.
- Statically prove the **zero-copy freeze condition** (`len == cap`), guaranteeing `bytes-builder-freeze` returns the backing `$bytes` WasmGC array directly with zero `array.copy`.
- Statically prove **exact serialized byte contents** (including little-endian and big-endian `i32`/`i64` encoding round-trips) using `@b : (Seq i32)` and `(old b)` in helper postconditions.
- Leave unverified code and RFC-8 runtime WAT emission completely unchanged.

### Non-Goals
- Verifying aliased `bytes-builder` references stored inside tuples, records, ADTs, arrays, or captured by closures (tracked statically as `Escaped` and rejected in verified functions).
- Removing RFC-8's runtime `$frozen` check from emitted WAT (runtime checks remain defense-in-depth; optional elision is deferred to a future optimization RFC).
- General polymorphic mutable references or heap separation logic (polymorphic in-place arrays are handled separately via RFC-10 + RFC-39).

---

## 2. Typestate Abstract Domain & Anti-Aliasing Discipline

### 2.1 Abstract States (`src/verify/typestate.rs`)
For each local variable or parameter `b` of type `bytes-builder`, the typestate analyzer maintains a compile-time state:

```rust
pub enum BuilderState {
    /// Live mutable builder with symbolic length, capacity, and byte sequence `(Seq i32)`.
    Active {
        len: SmtTerm,     // Int: 0 <= len <= cap <= i32::MAX
        cap: SmtTerm,     // Int: 0 <= cap <= i32::MAX
        content: SmtTerm, // Seq_Int: seq-len == len, forall i. 0 <= get[i] <= 255
    },
    /// Consumed by `bytes-builder-freeze` (or a callee that freezes `b`).
    Frozen,
    /// Joined from an `Active` and a `Frozen` branch; no further builder ops allowed.
    MaybeFrozen,
}
```

### 2.2 Specification Predicates & `(old b)`
Inside `requires`, `ensures`, `invariant`, and `assert-by`, functions operating on `bytes-builder` may use built-in ghost accessors:

| Spec Form | Type | Meaning |
| :--- | :--- | :--- |
| `(builder-active? b)` | `bool` | `b` is in `Active` state (not frozen) |
| `(builder-frozen? b)` | `bool` | `b` is in `Frozen` state |
| `(builder-len b)` | `int` | Current logical byte length (`0 <= len <= cap`) |
| `(builder-cap b)` | `int` | Current backing array capacity (`0 <= cap <= 2147483647`) |
| `(zero-copy-freeze? b)` | `bool` | Shorthand for `(and (builder-active? b) (= (builder-len b) (builder-cap b)))` |
| `@b` (or `(model b)`) | `(Seq i32)` | Current byte sequence (`(seq-len @b) == (builder-len b)`) |
| `(old b)` | `bytes-builder` | Pre-state snapshot of parameter `b` in a callee's `ensures` clause (e.g., `(builder-len (old b))`, `@(old b)`) |

### 2.3 Linear Anti-Aliasing Rule (Why No Borrow Checker Is Needed)
In verified mode (`wilo verify`), `src/verify/typestate.rs` enforces a simple syntactic non-aliasing rule on `bytes-builder` values:
1. **No duplication:** Binding a local `let [b2 b1]` moves ownership from `b1` to `b2` (`b1` becomes inaccessible); passing the same `bytes-builder` twice to a single call `(f b b)` is rejected.
2. **No heap/closure escape:** Storing a `bytes-builder` into a `tuple`, `record`, `ADT`, `array`, or capturing it in a `fn`/`letrec` closure is rejected in verified functions.
3. **Callee contract modes:** A function taking `^bytes-builder b` declares in its `ensures` whether `b` remains `(builder-active? b)` (non-consuming mutation helper returning `unit` or a value) or transitions to `(builder-frozen? b)` (consuming freezer). When `b` stays `Active`, the caller's `b` automatically receives the callee's post-state `(len', cap', content')` with zero framing axioms needed for any other variable!

---

## 3. Operation Transfer Rules & Exact Byte Semantics

Every RFC-8 built-in emits (a) precondition VCs proving trap-freedom and (b) a pure state transition updating `(len, cap, content)` or marking `Frozen`:

| Built-in | Precondition VCs | Post-State / Result Model |
| :--- | :--- | :--- |
| `bytes-builder-new` | `true` | Fresh `Active(0, 0, seq-empty)` |
| `bytes-builder-with-capacity cap` | `0 <= cap <= i32::MAX` | Fresh `Active(0, cap, seq-empty)` |
| `bytes-builder-zeroed n` | `0 <= n <= i32::MAX` | Fresh `Active(n, n, (seq-const n 0))` |
| `bytes-builder-len b` | `Active(b)` | Result `= len` (state unchanged) |
| `bytes-builder-get b i` | `Active(b) ∧ 0 <= i < len` | Result `= (seq-get content i)` (`0..=255`) |
| `bytes-builder-set b i v` | `Active(b) ∧ 0 <= i < len` | `content' = (seq-set content i (v mod 256))` |
| `bytes-builder-set-i32-le b i v` | `Active(b) ∧ 0 <= i ∧ i + 4 <= len` | Writes `le32(v)` bytes at `i..i+4` |
| `bytes-builder-set-i32-be b i v` | `Active(b) ∧ 0 <= i ∧ i + 4 <= len` | Writes `be32(v)` bytes at `i..i+4` |
| `bytes-builder-set-i64-le b i v` | `Active(b) ∧ 0 <= i ∧ i + 8 <= len` | Writes `le64(v)` bytes at `i..i+8` |
| `bytes-builder-set-i64-be b i v` | `Active(b) ∧ 0 <= i ∧ i + 8 <= len` | Writes `be64(v)` bytes at `i..i+8` |
| `bytes-builder-push b v` | `Active(b) ∧ len + 1 <= i32::MAX` | `len' = len + 1`, `cap' = grow(cap, len')`, `content' = (seq-push content (v mod 256))` |
| `bytes-builder-push-bytes b src` | `Active(b) ∧ len + (bytes-len src) <= i32::MAX` | `len' = len + (bytes-len src)`, `cap' = grow(cap, len')`, `content' = (seq-concat content @src)` |
| `bytes-builder-push-i32/i64-le/be` | `Active(b) ∧ len + W <= i32::MAX` | Appends `W ∈ {4, 8}` encoded bytes, growing `cap` if `len' > cap` |
| `bytes-builder-freeze b` | `Active(b)` | Transitions `b` → `Frozen`; result `res : bytes` satisfies `@res = content` |

### 3.1 Capacity Growth & Zero-Copy Freeze
The capacity transfer function `grow(cap, need)` models RFC-8 Section 2.2:
- If `need <= cap`, then `cap' = cap` (no reallocation).
- Otherwise `cap' >= need` and `cap' <= i32::MAX`.
- Thus, if a builder is initialized with `(bytes-builder-zeroed 4096)` (so `len = 4096, cap = 4096`) and only receives `bytes-builder-set*` writes, or initialized with `(bytes-builder-with-capacity N)` and receives exactly `N` pushed bytes, the solver automatically proves `len == cap`, discharging `(zero-copy-freeze? b)` at `bytes-builder-freeze`!

### 3.2 Endianness Round-Trip Axioms
In `src/verify/smt/`, fixed-width endianness encoders (`le32`, `be32`, `le64`, `be64`) are defined via exact bitvector-to-byte extraction (`((_ extract 7 0) bv)`, `((_ extract 15 8) bv)`, etc.), matching `bytes-get-i32-le/be` and `bytes-get-i64-le/be`. This makes round-trip properties such as:
```clojure
(= (bytes-get-i32-be page 0) magic)
(= (bytes-get-i64-le page 8) lsn)
```
prove automatically by SMT bitvector + array theory without manual bitwise lemmas.

### 3.3 Branch Joins & Tail Loops
- **`if` / `match` joins:** If both branches leave `b` `Active`, `typestate.rs` joins `(len, cap, content)` with `(ite cond then_val else_val)`. If both leave `b` `Frozen`, the join is `Frozen`. If one branch freezes `b` and the other leaves it `Active`, the join is `MaybeFrozen`, which statically rejects any subsequent `bytes-builder-*` call on `b`.
- **Tail-recursive loops:** A tail-recursive helper taking `^bytes-builder b` carries `(requires (builder-active? b))` and `(invariant ...)` describing `(builder-len b)`, `(builder-cap b)`, and prefix/slice properties of `@b`.

---

## 4. Compiler & Verifier Architecture Changes

| Module | Changes |
| :--- | :--- |
| `src/verify/typestate.rs` (new) | Flow-sensitive typestate & non-aliasing checker for `bytes-builder`; tracks `Active`/`Frozen`/`MaybeFrozen` across `let`, `do`, `if`, `match`, and calls. |
| `src/verify/vcgen.rs` | Delegate `bytes-builder-*` built-ins and `(old b)` snapshots to `typestate.rs`; translate `builder-active?`, `builder-frozen?`, `builder-len`, `builder-cap`, and `zero-copy-freeze?`. |
| `src/verify/smt/` | Emit `le32`/`be32`/`le64`/`be64` bitvector byte-packing definitions shared between `bytes-builder-set/push-*` and `bytes-get-*`. |
| `src/emit_wat/` | **No changes.** Runtime WAT emission remains identical to RFC-8. |

---

## 5. End-to-End Example

```clojure
(defn write-page-header [^bytes-builder b ^i32 magic ^i64 page-id ^i64 lsn] -> unit
  (requires (and (builder-active? b)
                 (= (builder-len b) 4096)
                 (= (builder-cap b) 4096)))
  (ensures [_]
    (and (builder-active? b)
         (= (builder-len b) 4096)
         (= (builder-cap b) 4096)
         (= (seq-slice @b 0 4) (be32-bytes magic))
         (= (seq-slice @b 8 16) (le64-bytes page-id))
         (= (seq-slice @b 16 24) (le64-bytes lsn))
         ;; Bytes outside header 0..24 are untouched
         (= (seq-slice @b 24 4096) (seq-slice @(old b) 24 4096))))
  (do
    (bytes-builder-set-i32-be b 0 magic)
    (bytes-builder-set-i64-le b 8 page-id)
    (bytes-builder-set-i64-le b 16 lsn)))

(defn build-empty-page [^i64 page-id ^i64 lsn] -> bytes
  (ensures [page]
    (and (= (bytes-len page) 4096)
         (= (bytes-get-i32-be page 0) 1464421455i32) ;; "WILO"
         (= (bytes-get-i64-le page 8) page-id)
         (= (bytes-get-i64-le page 16) lsn)
         (= (bytes-get page 4095) 0i32)))
  (let [b (bytes-builder-zeroed 4096)]
    (do
      (write-page-header b 1464421455i32 page-id lsn)
      (assert-by (zero-copy-freeze? b))
      (bytes-builder-freeze b))))
```

`wilo verify` statically proves: (1) zero post-freeze traps, (2) zero bounds traps, (3) zero-copy `bytes-builder-freeze`, (4) exact big/little-endian header round-trips, and (5) untouched trailing zero bytes at offset `4095`.

---

## 6. Verification Strategy

1. **Typestate rejection tests (`tests/verify_typestate.rs`):**
   - Reject use-after-freeze (`bytes-builder-len`, `bytes-builder-set`, `bytes-builder-push`, and double `bytes-builder-freeze`).
   - Reject conditional freeze (`if cond (bytes-builder-freeze b) (bytes-empty)`) followed by any operation on `b` (`MaybeFrozen` error).
   - Reject aliasing (`(f b b)`), storing `b` into a tuple/record/array, or capturing `b` in a closure inside verified functions.
2. **Bounds & zero-copy proof tests (`tests/verify_typestate.rs`):**
   - Reject `bytes-builder-set-i64-le b 4090 v` on a 4096-byte builder (reports exact counterexample `4090 + 8 > 4096`).
   - Prove `zero-copy-freeze?` for both `bytes-builder-zeroed` and `bytes-builder-with-capacity` + exact pushes, and reject `zero-copy-freeze?` when `len < cap`.
3. **Byte-content & round-trip tests:**
   - Verify 4 KiB page serialization (`write-page-header` + `build-empty-page`), LE/BE `i32`/`i64` round-trips including negative values and `i64::MIN`/`i64::MAX`, and `(old b)` frame preservation across multi-step serialization helpers.
