# RFC-39: Pure-Semantics Verification of Unique In-Place Updates (RFC-10 Bridge)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-10 (`docs/rfcs/rfc-10.md`), RFC-19 (`docs/rfcs/rfc-19.md`), RFC-23 (`docs/rfcs/rfc-23.md`), RFC-36 (`docs/rfcs/rfc-36.md`)
- **Target:** Bridging RFC-10's uniqueness type system (`(uniq (array T))`, `(read (array T))`, `array-set!`, `array-swap!`) with `src/verify/vcgen.rs` so unique in-place array mutations verify with pure functional SMT array updates (`store`)—eliminating separation logic and heap framing—and support `defequiv` equivalence proofs against pure reference implementations

---

## 1. Summary

In imperative languages (C, Java, Rust without prophecy simplification), formally verifying in-place array algorithms such as sorting, partitioning, or page compaction requires either **separation logic** (`points-to`, separating conjunction `*`, frame rules) or a **global mutable heap model** (`Heap : Array Ref (Array Val)`) with tedious non-aliasing assertions between every pair of references.

Wilo's RFC-10 uniqueness type system (`src/typecheck/uniqueness.rs`) solves this problem structurally. Because RFC-10 statically guarantees that every `(uniq (array T))` value has **at most one live reference** at its point of consumption, and that `(read (array T))` borrows cannot escape their call frame, an in-place WasmGC `array.set` performed by `array-set!` or `array-swap!` is **observationally indistinguishable from a pure functional array update**.

RFC-39 bridges `src/typecheck/uniqueness.rs` and `src/verify/vcgen.rs` so that:
1. Every RFC-10 unique array operation lowers directly to a **pure functional `(Seq T)` / SMT `store` update** during verification condition generation.
2. In-place tail-recursive algorithms are verified using ordinary functional contracts (`requires`/`ensures`/`decreases`/`invariant`) with **zero heap model, zero framing predicates, and zero `(old ...)` boilerplate**.
3. Optimized in-place `(uniq (array T))` routines can be proved extensionally identical to simple pure `(array T)` or `(Seq T)` reference algorithms using RFC-36's **`defequiv`**.

### Goals
- Leverage RFC-10's compile-time uniqueness guarantee to keep `src/verify/vcgen.rs` 100% pure-functional for `(uniq (array T))` and `(read (array T))`.
- Verify trap-freedom (bounds checks) and full functional correctness (sortedness, permutation preservation, page-slot compaction) for in-place array code.
- Integrate seamlessly with `defequiv` (RFC-36) so engineers can write a crystal-clear pure specification and prove an in-place `array-set!`/`array-swap!` implementation equivalent to it.
- Require zero changes to RFC-10's runtime WasmGC code generation.

### Non-Goals
- Verifying aliased mutable arrays or general reference graphs (out of scope for RFC-10 and Wilo).
- Supporting uniqueness polymorphism or `uniq` captures in closures before RFC-10 itself adds them.
- Implementing RFC-10 itself (RFC-39 activates automatically once RFC-10 is enabled; its `vcgen.rs` hooks remain dormant otherwise).

---

## 2. Soundness Argument: Why Uniqueness Eliminates Separation Logic

Consider a runtime WasmGC `$arr_N` value `u : (uniq (array T))`. RFC-10's three static rules enforce:

1. **Affine consumption:** After `(let [u1 (array-set! u i v)] body)`, the binding `u` is marked `Consumed` by `src/typecheck/uniqueness.rs` and can never be read again along that control-flow path.
2. **Non-escaping reads:** Any `(read (array T))` borrow of `u` completes strictly before `u` is consumed, and cannot be stored in any heap object or closure.
3. **One-way freeze (`uniq` → `shared`):** Once `u` is coerced via `(as (array T) u)`, `u` is consumed and the resulting shared reference can never be mutated again.

**Soundness consequence:** At the exact instant `array-set!` or `array-swap!` mutates the WasmGC array backing `u` in place, **no other reachable program variable aliases that array**. Therefore, replacing the in-place WasmGC `array.set` with a pure mathematical `(seq-set @u i v)` (SMT `(store arr i v)`) is **100% semantics-preserving** with respect to every observable expression in the program.

> **Verification Precondition:** `src/verify/vcgen.rs` runs **strictly after** `src/typecheck/uniqueness.rs` succeeds. If uniqueness checking fails, verification is aborted immediately—ensuring the pure-functional SMT encoding can never be applied to aliased mutable arrays.

---

## 3. VCGen Lowering for RFC-10 Built-ins

Because `(uniq (array T))`, `(read (array T))`, and `(array T)` all share the same abstract mathematical model `(Seq T)` (RFC-37), `src/verify/vcgen.rs` erases uniqueness qualifiers when projecting to SMT sorts and lowers RFC-10 built-ins directly to pure sequence operations:

| RFC-10 Operation | Precondition VCs (Trap-Freedom) | Pure SMT Result Model (`@res : (Seq T)`) |
| :--- | :--- | :--- |
| `(array-make-uniq n v)` | `0 <= n <= i32::MAX` | `(seq-const n v)` |
| `(array-clone-uniq xs)` | `true` | `@xs` |
| `(array-set! u i v)` | `0 <= i < (seq-len @u)` | `(seq-set @u i v)` |
| `(array-swap! u i j)` | `0 <= i < (seq-len @u) ∧ 0 <= j < (seq-len @u)` | `(seq-set (seq-set @u i (seq-get @u j)) j (seq-get @u i))` |
| `(array-len xs)` | `true` | `(seq-len @xs)` |
| `(array-get xs i)` | `0 <= i < (seq-len @xs)` | `(seq-get @xs i)` |
| `(as (array T) u)` | `true` | `@u` (identity in SMT; zero-cost freeze at runtime) |

### 3.1 Pass-and-Return Loops Without `(old ...)`
Unlike `bytes-builder` (RFC-38), which mutates a handle in place and returns `unit`, RFC-10 functions use **pass-and-return** style: `(fn [... (uniq (array T))] (uniq (array T)))`. Consequently:
- The parameter `xs` naturally names the pre-state sequence `@xs`, and the return value `res` names the post-state sequence `@res`—no `(old xs)` operator is needed.
- Every tail-recursive loop updating `xs` via `array-set!` or `array-swap!` verifies identically to a pure recursive function over `(array T)`, while still compiling to zero-allocation `return_call` + in-place `array.set`.
- Functions that only inspect `(read (array T))` parameters are eligible for `^pure` and can be called freely inside specifications (if marked `^pure` and `^total`).

### 3.2 Permutation & Multiset Helpers (`std/spec.wilo`)
In-place array algorithms (sorting, Fisher-Yates shuffle, partitioning, page compaction) heavily rely on proving that swaps preserve elements. `std/spec.wilo` supplies a ghost predicate `(seq-perm? s1 s2)` (backed by element-count multisets `(Map a int)` from RFC-37) along with automatic `deflemma` rules:
- `seq-perm-refl`: `(seq-perm? s s)`
- `seq-perm-trans`: `(==> (and (seq-perm? a b) (seq-perm? b c)) (seq-perm? a c))`
- `seq-perm-swap`: `(==> (and (<= 0 i) (< i (seq-len s)) (<= 0 j) (< j (seq-len s))) (seq-perm? s (seq-swap s i j)))`

Because `array-swap!` lowers directly to `seq-swap`, `seq-perm-swap` discharges permutation invariants in a single solver step.

---

## 4. Equivalence Proofs Against Pure References (`defequiv`)

Because `(uniq (array T))` and `(array T)` share identical SMT models `(Seq T)`, RFC-36's `defequiv` bridges pure specifications and in-place implementations with zero friction:

```clojure
(defequiv reverse-equiv [xs]
  (requires true)
  (= @(as (array i64) (reverse-inplace (array-clone-uniq xs)))
     @(reverse-pure xs)))
```

When verifying `reverse-equiv`, `vcgen.rs` simply equates the pure `(Seq i64)` models of both functions. An engineering team can prototype and verify high-level properties on `reverse-pure` (or a pure compaction spec), then prove the zero-allocation `uniq` implementation extensionally equal via `defequiv`.

### 4.1 Interaction with `bytes-builder` (RFC-38) & Future `(uniq bytes)`
- Programs frequently combine RFC-8/RFC-38 `bytes-builder` (for fixed-layout binary headers) with RFC-10/RFC-39 `(uniq (array T))` (for sorting keys or compacting page slot directories before writing them out). Because both passes lower to RFC-37 `(Seq ...)` without a shared mutable heap sort, they compose cleanly within the same function.
- If RFC-10 is later extended to `(uniq bytes)` (`bytes-set!`), the exact same pure-functional `Seq i32` lowering applies with zero changes to `src/verify/vcgen.rs` beyond registering the new built-in.

---

## 5. Compiler & Verifier Architecture Changes

| Module | Changes |
| :--- | :--- |
| `src/typecheck/uniqueness.rs` | Export pass completion witness (`UniquenessChecked`) consumed by `src/verify/vcgen.rs` so pure-semantics lowering is statically gated on uniqueness soundness. |
| `src/verify/vcgen.rs` | Erase `uniq`/`read` qualifiers when mapping types to SMT sorts; add pure `Seq` lowering rules for `array-make-uniq`, `array-clone-uniq`, `array-set!`, and `array-swap!`. |
| `src/verify/smt/` | Reuse RFC-37 `Seq` encoding (`store` / `select`)—no heap sort or separation-logic backend required. |
| `std/spec.wilo` | Add `seq-swap`, `seq-perm?`, and `seq-perm-swap` / `seq-perm-trans` lemmas. |

---

## 6. End-to-End Example

```clojure
;; Pure specification: reversed sequence at every index
(defspec seq-reversed? [^((Seq i64)) a ^((Seq i64)) b] -> bool
  (and (= (seq-len a) (seq-len b))
       (forall [^int k]
         (==> (and (<= 0 k) (< k (seq-len a)))
              (= (seq-get b k) (seq-get a (- (- (seq-len a) 1) k)))))))

;; In-place O(1)-space tail-recursive reversal using RFC-10 uniqueness
(defn reverse--loop [^i64 lo ^i64 hi ^(uniq (array i64)) xs ^(ghost (Seq i64)) orig]
  -> (uniq (array i64))
  (requires (and (= (seq-len @xs) (seq-len orig))
                 (<= 0 lo) (<= hi (seq-len orig))
                 (= (+ lo hi) (- (seq-len orig) 1))
                 (forall [^int k]
                   (==> (and (<= 0 k) (< k lo))
                        (and (= (seq-get @xs k) (seq-get orig (- (- (seq-len orig) 1) k)))
                             (= (seq-get @xs (- (- (seq-len orig) 1) k)) (seq-get orig k)))))
                 (forall [^int k]
                   (==> (and (<= lo k) (<= k hi))
                        (= (seq-get @xs k) (seq-get orig k))))))
  (ensures [res]
    (and (seq-reversed? orig @res)
         (seq-perm? orig @res)))
  (decreases (max 0 (+ (- hi lo) 1)))
  (if (>= lo hi)
    xs
    (reverse--loop (+ lo 1) (- hi 1) (array-swap! xs lo hi) orig)))

(defn reverse-inplace [^(uniq (array i64)) xs] -> (uniq (array i64))
  (ensures [res]
    (and (seq-reversed? @xs @res)
         (seq-perm? @xs @res)))
  (let [n (array-len xs)]
    (if (<= n 1)
      xs
      (reverse--loop 0 (- n 1) xs @xs))))
```

At runtime, `reverse-inplace` performs zero heap allocations and runs in a single `return_call` loop of WasmGC `array.set` instructions; at verification time, `wilo verify` discharges both `seq-reversed?` and `seq-perm?` using pure SMT array `store`/`select` equations.

---

## 7. Verification Strategy

1. **Uniqueness-gate safety tests (`tests/verify_uniq.rs`):**
   - Verify that if `src/typecheck/uniqueness.rs` rejects a program (double consumption, `(read ...)` escape, `uniq` closure capture), `wilo verify` fails before VCGen and never emits a bogus "verified" result.
2. **In-place algorithm verification suite (`tests/verify_uniq.rs`):**
   - Verify `reverse-inplace`, in-place insertion sort (sortedness + `seq-perm?`), and a 4 KiB page-slot compaction loop using `array-set!` and `array-swap!`.
   - Negative tests: off-by-one swap index `(array-swap! xs lo (+ hi 1))` rejected with concrete bounds counterexample; broken loop invariant rejected cleanly.
3. **`defequiv` bridge tests:**
   - Verify `(defequiv ...)` proving `reverse-inplace` and in-place insertion sort match pure `(array i64)` reference implementations.
   - Verify compiled `.wat` output runs identically in `wasmtime` with zero extra allocations compared to unannotated RFC-10 code.
