# RFC-43: Specification Standard Library (`std/spec.wilo`) and Verified `Option` / `Result`

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-6 (`docs/rfcs/rfc-6.md`), RFC-7 (`docs/rfcs/rfc-7.md`), RFC-31 (`docs/rfcs/rfc-31.md`), RFC-32 (`docs/rfcs/rfc-32.md`), RFC-34 (`docs/rfcs/rfc-34.md`), RFC-37 (`docs/rfcs/rfc-37.md`)
- **Target:** Pure-Wilo ghost specification library (`std/spec.wilo`) plus fully verified contracts and algebraic laws for `std/option.wilo` and `std/result.wilo` with zero runtime overhead

---

## 1. Summary

Phases 1–4 of Wilo's formal verification roadmap establish contracts, SMT verification, ghost code, proof structuring, mathematical models (`Seq`, `Map`, `Set`), and erasure. To avoid repeating foundational proof obligations across every verified collection (`Vec`, `OrdMap`, `HashMap`, binary codecs, and user programs), Wilo needs a shared, reusable specification library written in pure Wilo.

RFC-43 introduces:
1. **`std/spec.wilo`:** A 100% ghost specification standard library providing reusable `defspec` predicates and `deflemma` libraries over `(Seq a)`, `(Map k v)`, `(Set a)`, fixed-width integer/bit-twiddling arithmetic, sequence permutations/sortedness, and array/byte-sequence model bridges.
2. **Verified `std/option.wilo`:** Exact `^pure` / `^total` contracts for all five combinators (`option-some?`, `option-none?`, `option-unwrap-or`, `option-map`, `option-and-then`) plus mechanized functor and monad laws.
3. **Verified `std/result.wilo`:** Exact `^pure` / `^total` contracts for all eight combinators (`result-ok?`, `result-err?`, `result-unwrap-or`, `result-map`, `result-map-err`, `result-and-then`, `result-ok`, `result-err`) plus mechanized functor, bifunctor, and monad laws.

### Goals
- **Zero runtime overhead:** Every declaration in `std/spec.wilo` is ghost-only (`defspec`, `deflemma`, `defmodel`, `defrefine`), and every contract/lemma attached to `std/option.wilo` and `std/result.wilo` erases completely during normal `wilo build` / `wilo run`—producing byte-for-byte identical `.wat` output to unverified builds.
- **Zero compiler changes:** All definitions live in `std/*.wilo`, exercising the Phase 1–4 verification language directly.
- **Stable trigger discipline:** Lemmas in `std/spec.wilo` are marked `opaque` where needed and invoked explicitly via `assert-by` / `calc` / lemma calls so SMT solver instantiation stays deterministic and avoids quantifier matching loops.

### Non-Goals
- Adding runtime assertions or altering the executable definitions in `std/option.wilo` or `std/result.wilo`.
- Introducing a general typeclass/trait hierarchy for `Functor` or `Monad` (laws are stated polymorphically over `Option` and `Result` directly).

---

## 2. `std/spec.wilo` Design

`std/spec.wilo` is imported by verified standard-library modules and user proof files under `wilo verify` (and ignored/erased under `wilo build` / `wilo run`). It is organized into four focused sections.

### 2.1 `Seq`, `Map`, and `Set` Algebraic Lemmas

While RFC-37 defines primitive constructors and axioms for `(Seq a)`, `(Map k v)`, and `(Set a)`, real collection proofs repeatedly need derived identities that benefit from explicit, reusable lemmas rather than repeated inductive proofs:

| Lemma Group | Key `deflemma` Exports |
| :--- | :--- |
| **`Seq` algebra** | `lemma-seq-concat-assoc`, `lemma-seq-concat-empty-left`, `lemma-seq-concat-empty-right`, `lemma-seq-concat-index`, `lemma-seq-slice-concat`, `lemma-seq-update-get`, `lemma-seq-push-pop`, `lemma-seq-extensional` |
| **`Map` algebra** | `lemma-map-insert-get`, `lemma-map-remove-get`, `lemma-map-insert-len`, `lemma-map-remove-len`, `lemma-map-disjoint-union-len`, `lemma-map-disjoint-union-get`, `lemma-map-extensional` |
| **`Set` algebra** | `lemma-set-insert-mem`, `lemma-set-remove-mem`, `lemma-set-union-disjoint-len`, `lemma-set-subset-trans`, `lemma-set-extensional` |

```clojure
;; Excerpt from std/spec.wilo
(deflemma lemma-seq-concat-index [a] [s1 s2 i]
  (requires (and (<= 0 i) (< i (+ (seq-len s1) (seq-len s2)))))
  (ensures (= (seq-get (seq-concat s1 s2) i)
              (if (< i (seq-len s1))
                (seq-get s1 i)
                (seq-get s2 (- i (seq-len s1))))))
  ;; Discharged directly by RFC-37 sequence axioms + linear int arithmetic
  nil)

(deflemma lemma-map-disjoint-union-len [k v] [m1 m2]
  (requires (set-disjoint? (map-keys m1) (map-keys m2)))
  (ensures (= (map-len (map-union m1 m2))
              (+ (map-len m1) (map-len m2))))
  (by-induction m1 ...))
```

### 2.2 Arithmetic & Bit-Twiddling Lemmas

Persistent tries (`std/vec.wilo`, `std/hashmap.wilo`) and binary codecs (`std/bytes_codec.wilo`) rely on modular arithmetic and fixed-width bitwise identities where nonlinear/bitvector reasoning is expensive if rediscovered per function. `std/spec.wilo` packages them once:

- **Power-of-two & 5-bit radix lemmas (for `Vec` and `HashMap`):**
  - `lemma-pow2-pos`, `lemma-pow2-mono`, `lemma-pow2-add` (`pow2(a + b) == pow2(a) * pow2(b)`).
  - `lemma-radix32-decompose`: for `0 <= i < pow2(shift + 5)` and `shift % 5 == 0`, `(bit-and (shr-u i shift) 31)` lies in `0..=31` and reconstructs `i` uniquely with its lower `shift` bits.
  - `lemma-tail-offset-bounds`: for `len >= 32`, `off = (bit-and (- len 1) (bit-not 31))` satisfies `off % 32 == 0`, `0 <= off < len`, and `1 <= len - off <= 32`.
- **32-bit bitmap & `popcnt` lemmas (for `HashMap`):**
  - `lemma-popcnt-range`: for any `^i32 bm`, `0 <= (i32->i64-u (popcnt bm)) <= 32`.
  - `lemma-bitmap-mask-low-bits`: for `0 <= slot < 32` and `bit = (shl 1i32 (i64->i32 slot))`, two's-complement wrapping `(- bit 1i32)` sets exactly bits `0..(slot - 1)` (including `slot == 31`, where `bit == -2147483648i32` and `(- bit 1i32) == 2147483647i32`).
  - `lemma-popcnt-index-bounds`: for `idx = (i32->i64-u (popcnt (bit-and bm (- bit 1i32))))`:
    - Always `0 <= idx <= (i32->i64-u (popcnt bm))`.
    - When `(!= (bit-and bm bit) 0i32)`, strictly `0 <= idx < (i32->i64-u (popcnt bm))`.
    - Inserting `bit` into `bm` preserves indices `< idx`, shifts indices `>= idx` up by `1`, and increments `popcnt` by `1` (`lemma-popcnt-bit-or`).
    - Removing `bit` via `bit-xor` preserves indices `< idx`, shifts indices `> idx` down by `1`, and decrements `popcnt` by `1` (`lemma-popcnt-bit-xor`).

### 2.3 Order, Uniqueness, and Permutation Predicates

Shared across `std/ordmap.wilo`, `std/hashmap.wilo`, and verified sorting/traversal code:

```clojure
(defspec seq-sorted? [a: Ord] [s] -> bool
  (forall [^int i ^int j]
    (==> (and (<= 0 i) (< i j) (< j (seq-len s)))
         (<= (seq-get s i) (seq-get s j)))))

(defspec seq-strictly-sorted? [a: Ord] [s] -> bool
  (forall [^int i ^int j]
    (==> (and (<= 0 i) (< i j) (< j (seq-len s)))
         (< (seq-get s i) (seq-get s j)))))

(defspec seq-nodup? [a: Eq] [s] -> bool
  (forall [^int i ^int j]
    (==> (and (<= 0 i) (< i j) (< j (seq-len s)))
         (!= (seq-get s i) (seq-get s j)))))

(defspec seq-count [a: Eq] [s x] -> int
  (decreases (seq-len s))
  (if (= (seq-len s) 0)
    0
    (+ (if (= (seq-get s 0) x) 1 0)
       (seq-count (seq-slice s 1 (seq-len s)) x))))

(defspec seq-permutation? [a: Eq] [s1 s2] -> bool
  (and (= (seq-len s1) (seq-len s2))
       (forall [x] (= (seq-count s1 x) (seq-count s2 x)))))
```

Companion lemmas include `lemma-strictly-sorted-implies-nodup`, `lemma-strictly-sorted-concat` (used by `ordmap--to-array`), and `lemma-permutation-trans`.

### 2.4 Array, Bytes, and Fold Model Bridges

To connect runtime Wilo `(array a)` and `bytes` operations to mathematical `(Seq a)` and `(Seq i32)` without duplicating axioms:

- `(defmodel (array a) -> (Seq a) array-seq)` with bridge lemmas for `array-len`, `array-get`, `array-set`, `array-push`, `array-slice`, `array-concat`, `array-insert`, `array-remove`, and `array-init`.
- `(defmodel bytes -> (Seq i32) bytes-seq)` where every element satisfies `(<= 0 b)` and `(<= b 255)` (refined as `(defrefine u8-byte [b i32] (and (<= 0i32 b) (<= b 255i32)))`).
- `defspec seq-foldl` and `lemma-seq-foldl-concat`: proves that left-folding over `(seq-concat s1 s2)` equals `(seq-foldl f (seq-foldl f init s1) s2)` for any `^pure` step function `f`—directly reused by `vec-fold` (RFC-44) and `ordmap-fold` (RFC-45).

---

## 3. Formally Verified `std/option.wilo`

All five functions in `std/option.wilo` are verified in place by attaching contracts (erased outside `wilo verify`). Higher-order combinators require `f` to be `^pure` (and `^total` for totality preservation) when reasoning in pure specifications.

### 3.1 Function Contracts

| Function | Purity / Totality | Contract Summary |
| :--- | :--- | :--- |
| `option-some? [opt]` | `^pure ^total` | `(ensures [r] (<=> r (exists [x] (= opt (Some x)))))` |
| `option-none? [opt]` | `^pure ^total` | `(ensures [r] (<=> r (= opt (None))))` and `(<=> r (not (option-some? opt)))` |
| `option-unwrap-or [opt default]` | `^pure ^total` | `(ensures [r] (match opt [(Some x) (= r x)] [(None) (= r default)]))` |
| `option-map [f opt]` | `^pure ^total` (when `f` is `^pure ^total`) | `(ensures [r] (match opt [(Some x) (= r (Some (f x)))] [(None) (= r (None))]))` |
| `option-and-then [f opt]` | `^pure ^total` (when `f` is `^pure ^total`) | `(ensures [r] (match opt [(Some x) (= r (f x))] [(None) (= r (None))]))` |

```clojure
(defn ^pure ^total option-map [f opt]
  (ensures [res]
    (match opt
      [(Some x) (= res (Some (f x)))]
      [(None)   (= res (None))]))
  (match opt
    [(Some x) (Some (f x))]
    [(None)   (None)]))

(defn ^pure ^total option-and-then [f opt]
  (ensures [res]
    (match opt
      [(Some x) (= res (f x))]
      [(None)   (= res (None))]))
  (match opt
    [(Some x) (f x)]
    [(None)   (None)]))
```

### 3.2 Mechanized Algebraic Laws (`Option`)

`std/option.wilo` ships five `deflemma` theorems checked automatically by `wilo verify`:

1. **Functor identity (`lemma-option-map-id`):** `(= (option-map (fn [x] x) opt) opt)`.
2. **Functor composition (`lemma-option-map-compose`):** `(= (option-map g (option-map f opt)) (option-map (fn [x] (g (f x))) opt))`.
3. **Monad left identity (`lemma-option-left-id`):** `(= (option-and-then f (Some x)) (f x))`.
4. **Monad right identity (`lemma-option-right-id`):** `(= (option-and-then (fn [x] (Some x)) opt) opt)`.
5. **Monad associativity (`lemma-option-assoc`):**
   `(= (option-and-then g (option-and-then f opt)) (option-and-then (fn [x] (option-and-then g (f x))) opt))`.

---

## 4. Formally Verified `std/result.wilo`

All eight functions in `std/result.wilo` (`result-ok?`, `result-err?`, `result-unwrap-or`, `result-map`, `result-map-err`, `result-and-then`, `result-ok`, `result-err`) receive exact contracts matching their ADT structure:

### 4.1 Function Contracts

| Function | Contract Summary |
| :--- | :--- |
| `result-ok? [res]` | `(ensures [r] (<=> r (exists [x] (= res (Ok x)))))` |
| `result-err? [res]` | `(ensures [r] (<=> r (exists [e] (= res (Err e)))))` and `(<=> r (not (result-ok? res)))` |
| `result-unwrap-or [res default]` | `(ensures [r] (match res [(Ok x) (= r x)] [(Err _) (= r default)]))` |
| `result-map [f res]` | `(ensures [r] (match res [(Ok x) (= r (Ok (f x)))] [(Err e) (= r (Err e))]))` |
| `result-map-err [f res]` | `(ensures [r] (match res [(Ok x) (= r (Ok x))] [(Err e) (= r (Err (f e)))]))` |
| `result-and-then [f res]` | `(ensures [r] (match res [(Ok x) (= r (f x))] [(Err e) (= r (Err e))]))` |
| `result-ok [res]` | `(ensures [r] (match res [(Ok x) (= r (Some x))] [(Err _) (= r (None))]))` |
| `result-err [res]` | `(ensures [r] (match res [(Err e) (= r (Some e))] [(Ok _) (= r (None))]))` |

### 4.2 Mechanized Algebraic Laws (`Result`)

1. **Functor identity & composition (`lemma-result-map-id`, `lemma-result-map-compose`)** on the `Ok` channel.
2. **Error functor identity & composition (`lemma-result-map-err-id`, `lemma-result-map-err-compose`)** on the `Err` channel.
3. **Bifunctor commutativity (`lemma-result-bimap-commute`):**
   `(= (result-map f (result-map-err g res)) (result-map-err g (result-map f res)))`.
4. **Monad laws (`lemma-result-left-id`, `lemma-result-right-id`, `lemma-result-assoc`)** for `Ok` and `result-and-then`.
5. **Option projection duality (`lemma-result-ok-err-exclusive`):**
   `(<=> (option-some? (result-ok res)) (option-none? (result-err res)))`.

---

## 5. End-to-End Example

```clojure
;; Verify with: wilo verify std/spec.wilo std/option.wilo std/result.wilo app.wilo
;; Run with:    wilo run    std/option.wilo std/result.wilo app.wilo

(defn ^pure ^total parse-positive [^i64 x]
  (ensures [r]
    (if (> x 0)
      (= r (Ok x))
      (= r (Err "non-positive"))))
  (if (> x 0) (Ok x) (Err "non-positive")))

(defn ^pure ^total double-positive [^i64 x]
  (requires (< x 4611686018427387903))
  (ensures [r]
    (==> (> x 0) (= r (Ok (* 2 x)))))
  (result-map (fn [v] (* 2 v)) (parse-positive x)))

(deflemma lemma-double-positive-ok [^i64 x]
  (requires (and (> x 0) (< x 4611686018427387903)))
  (ensures (= (result-ok (double-positive x)) (Some (* 2 x))))
  (calc (= (result-ok (double-positive x))
           (result-ok (Ok (* 2 x)))
           (Some (* 2 x)))))
```

---

## 6. Verification Strategy

1. **Automated proof suite (`wilo verify`):**
   - `wilo verify std/spec.wilo` discharges every `Seq`/`Map`/`Set`, arithmetic, bit-twiddling, and permutation lemma with zero unproved `assume`s.
   - `wilo verify std/spec.wilo std/option.wilo std/result.wilo` discharges all 13 function contracts and all 14 algebraic law lemmas under a strict per-VC timeout (e.g., `< 2s` total).
2. **Negative mutation tests (`tests/verify_std.rs`):**
   - Deliberately weakening a contract (e.g. swapping `Some`/`None` in `option-unwrap-or`, dropping `slot < 32` in `lemma-bitmap-mask-low-bits`, or breaking monad associativity) must fail `wilo verify` with a concrete counterexample.
3. **Zero-overhead erasure regression test:**
   - Assert that `wilo build std/option.wilo std/result.wilo examples/result.wilo` emits identical `.wat` with and without contracts present, and that `std/spec.wilo` emits zero Wasm types, globals, or functions.
