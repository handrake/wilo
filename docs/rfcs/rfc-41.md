# RFC-41: Algebraic Laws for Built-in Constraints (`Eq`, `Ord`, `Hash`) and Audited Axioms (`defaxiom`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-11 (`docs/rfcs/rfc-11.md`), RFC-21 (`docs/rfcs/rfc-21.md`), RFC-23 (`docs/rfcs/rfc-23.md`), RFC-27 (`docs/rfcs/rfc-27.md`), RFC-31 (`docs/rfcs/rfc-31.md`)
- **Target:** Formal algebraic laws for Wilo's built-in `Eq`, `Ord`, and `Hash` constraints (explicitly resolving IEEE-754 `f32`/`f64` `NaN` partiality vs. strict total order), explicit `(defaxiom ...)` declarations, and `wilo verify --audit-axioms` trust-base auditing

---

## 1. Summary

Wilo does not have user-defined typeclasses; instead, polymorphism over equality, ordering, and hashing is governed by `src/types.rs`'s fixed bitmask constraints:

- `Constraint::EQ` (`MASK_EQ`): `i32`, `i64`, `f32`, `f64`, `bool`, `char`, `unit`, `str`, `bytes`
- `Constraint::ORD` (`MASK_ORD`): `i32`, `i64`, `f32`, `f64`, `char`, `str`, `bytes`
- `Constraint::HASH` (`MASK_HASH`): `i32`, `i64`, `bool`, `char`, `unit`, `str`, `bytes` (floats excluded in RFC-11)

Polymorphic proofs over `std/ordmap.wilo`, `std/hashmap.wilo`, binary search, or generic sorting depend critically on the algebraic laws of `=`, `<`, and `hash` (reflexivity, transitivity, trichotomy, hash congruence). However, **two soundness hazards** must be handled explicitly:

1. **IEEE-754 `f32`/`f64` `NaN` partiality:** Because `f32` and `f64` belong to `MASK_EQ` and `MASK_ORD`, blindly assuming `(= x x)` or `(or (< x y) (= x y) (> x y))` for every `x: Ord` is **unsound**—in Wasm/IEEE-754, `(= NaN NaN)` is `false` and `NaN` is incomparable with every float!
2. **Unchecked assumptions (axioms):** Complex libraries occasionally require unproved assumptions (e.g., cryptographic collision assumptions, host FFI contracts, or temporarily admitted lemmas). Left untracked, a single inconsistent assumption silently invalidates an entire verification suite.

RFC-41 establishes:
- **Sound, `NaN`-aware algebraic law tables** for `Eq`, `Ord`, and `Hash` in `src/verify/poly.rs`.
- **`(defaxiom ...)`** as the sole syntactic form for declaring an unproved assumption.
- **`wilo verify --audit-axioms`** to compute and report the exact transitive axiom dependency cone of `main` (enforcing zero user axioms for fully verified builds).

### Goals
- Prevent IEEE-754 `NaN` unsoundness in polymorphic `Eq`/`Ord` proofs without removing `f32`/`f64` from `MASK_EQ`/`MASK_ORD`.
- Guarantee that every law emitted for `Eq`, `Ord`, and `Hash` in `src/verify/poly.rs` is satisfied by every concrete member type's Wasm semantics.
- Provide explicit `(defaxiom ...)` syntax with mandatory reason annotations and ghost-only erasure.
- Ship `wilo verify --audit-axioms` (and `--allow-axiom <name>` / `--deny-axioms`) for transparent CI trust-base enforcement.

### Non-Goals
- Adding a user-defined trait/typeclass system or custom `Eq`/`Ord`/`Hash` instances.
- Changing Wasm IEEE-754 floating-point comparison instructions (`f64.eq`, `f64.lt`) at runtime.
- Proving cryptographic preimage/collision resistance of RFC-11's SplitMix64/FNV-1a hashes (only determinism and congruence `(= a b) ==> (= (hash a) (hash b))` are guaranteed).

---

## 2. Algebraic Laws of Built-in Constraints (`src/verify/poly.rs`)

### 2.1 The `valid-ord?` / `valid-eq?` Guard for IEEE-754 Partiality
To keep polymorphic proofs sound across **all** members of `MASK_EQ` and `MASK_ORD` while imposing **zero** proof burden on integer, `str`, or `bytes` callers, RFC-41 introduces a built-in spec predicate **`(valid-ord? x)`** (and alias **`(valid-eq? x)`**):

| Concrete Type | Definition of `(valid-ord? x)` / `(valid-eq? x)` |
| :--- | :--- |
| `i32`, `i64`, `bool`, `char`, `unit`, `str`, `bytes` | Literally `true` (const-folded away by `vcgen.rs`!) |
| `f32`, `f64` | `(not (nan? x))` (SMT `FloatingPoint` `(not (fp.isNaN x))`) |

**Key ergonomic consequence:** When a polymorphic function like `ordmap-get` requires `(valid-ord? k)` on keys:
- Instantiating `(OrdMap i64 v)`, `(OrdMap str v)`, or `(OrdMap bytes v)` simplifies `(valid-ord? k)` directly to `true`—callers write zero extra preconditions.
- Instantiating `(OrdMap f64 v)` automatically requires callers to prove `(not (nan? k))`, statically preventing `NaN` from corrupting AVL tree ordering!

### 2.2 Constraint Law Tables
When `src/verify/poly.rs` verifies a polymorphic function quantified over type variable `a`, it emits only the laws matching `a`'s constraint:

#### `Constraint::EQ`
- **Reflexivity (guarded):** `(==> (valid-eq? x) (= x x))`
- **Symmetry (unconditional):** `(<=> (= x y) (= y x))`
- **Transitivity (unconditional):** `(==> (and (= x y) (= y z)) (= x z))`
- **Negation (unconditional):** `(<=> (!= x y) (not (= x y)))`
- **Float note (`-0.0` vs `+0.0`):** In IEEE-754, `(= -0.0 +0.0)` is `true`. Therefore `poly.rs` models polymorphic `=` as an equivalence relation `eq_a` (not necessarily bit-level identity for floats), and forbids substituting `x` for `y` inside bit-observing float ops without bit-equality.

#### `Constraint::ORD`
All `Constraint::EQ` laws, plus (guarded by `(valid-ord? x)` / `(valid-ord? y)` / `(valid-ord? z)`):
- **Irreflexivity:** `(not (< x x))`
- **Asymmetry:** `(==> (< x y) (not (< y x)))`
- **Transitivity:** `(==> (and (< x y) (< y z)) (< x z))`
- **Trichotomy / Totality:** `(==> (and (valid-ord? x) (valid-ord? y)) (or (< x y) (= x y) (> x y)))`
- **Derived operator equivalences:**
  - `(<=> (> x y) (< y x))`
  - `(<=> (<= x y) (or (< x y) (= x y)))`
  - `(<=> (>= x y) (or (> x y) (= x y)))`

#### `Constraint::HASH`
Because `MASK_HASH` already excludes `f32` and `f64` (RFC-11), all `Hash` members have unconditional total equality and `Hash` laws need no `NaN` guard:
- **Determinism:** `hash` is modeled as a pure mathematical function `hash_a : a -> i64` (always returns the same `i64` for the same input within a program run).
- **Congruence:** `(forall [x y] (==> (= x y) (= (hash x) (hash y))))`
- **Concrete backing soundness:** For `i32`/`i64`/`bool`/`char` (`$hash_i64` SplitMix64), `unit` (`0`), `str` (`$hash_str` FNV-1a + SplitMix64), and `bytes` (`$hash_bytes` FNV-1a + SplitMix64), equality in Wilo implies identical underlying bits/bytes, so RFC-11's runtime implementations satisfy congruence unconditionally.

---

## 3. Explicit Audited Axioms (`defaxiom`)

### 3.1 Syntax
```clojure
(defaxiom axiom-name [param-list...]
  :reason "Short justification for why this assumption is trusted"
  (requires <bool-spec-expr>)
  (ensures <bool-spec-expr>))
```
- `:reason` is mandatory (non-empty string literal) so every unproved assumption documents its justification for human reviewers.
- Unlike `deflemma`, `defaxiom` generates **no** proof VC; instead, its quantified formula `(forall [params...] (==> requires ensures))` is injected into the SMT context whenever referenced (or marked global within its module).
- `defaxiom` is ghost-only and completely erased before `src/lower/`. Calling a `defaxiom` in runtime code is a typecheck error.
- **No silent `admit`:** Leaving a proof body empty or calling `(admit)` is rejected unless explicitly written as a top-level `defaxiom` (making every assumption grep-able and auditable).

### 3.2 Trust-Base Auditing (`wilo verify --audit-axioms`)
`wilo verify --audit-axioms [files...]` walks the verified call/proof graph starting from `main` (or `--entry <fn>`) and collects:

1. **User axioms (`defaxiom`):** Every `defaxiom` transitively referenced by any function, contract, or lemma reachable from the entry point.
2. **Built-in primitive axioms:** Compiler-provided axioms actually exercised by the program (e.g., `wasi:fs-pwrite` / `wasi:fs-sync` from RFC-40 when `fs--*` is used; `prim:ord-laws` for polymorphic `Ord`).

Example output:
```text
Axiom Audit Report (entry: main)
  Built-in trusted primitives (2):
    - prim:hash-congruence (used by: std/hashmap.wilo:hashmap-get)
    - wasi:fs-atomic-rename (used by: app.wilo:commit-manifest)
  User axioms (1):
    - app.wilo:14:1 `crc32-collision-free`
        reason: "Hardware CRC32 integrity assumption for single-bit flips"
        chain:  main -> verify-page -> lemma-page-crc -> crc32-collision-free

Result: FAILED (1 unallowed user axiom; pass --allow-axiom crc32-collision-free to permit)
```

- **CLI flags:**
  - `--audit-axioms`: Prints the full report and exits non-zero if **any** user `defaxiom` is transitively depended on, unless allowlisted via repeatable `--allow-axiom <name>`.
  - `--deny-axioms`: Fails immediately if any `defaxiom` exists anywhere in the compilation unit (even if unreachable from `main`), ideal for `std/` CI pipelines.

---

## 4. Compiler & Verifier Architecture Changes

| Module | Changes |
| :--- | :--- |
| `src/ast.rs` & `src/parser.rs` | Parse `(defaxiom name [params] :reason "..." (requires ...) (ensures ...))`; recognize `valid-ord?`, `valid-eq?`, and `nan?` in spec positions. |
| `src/verify/poly.rs` | Emit `NaN`-guarded `Eq`/`Ord` laws and unconditional `Hash` congruence laws per constrained type variable; const-fold `valid-ord?` to `true` for non-float instantiations. |
| `src/verify/vcgen.rs` | Track exact per-function/per-lemma axiom dependency edges (`AxiomDepGraph`) during VC generation. |
| `src/main.rs` | Add `--audit-axioms`, `--allow-axiom <name>`, and `--deny-axioms` flags to `wilo verify`. |

---

## 5. End-to-End Example

```clojure
;; Polymorphic binary search over any Ord element type (safe for i64, str, bytes, AND f64!)
(defspec sorted? [^((Seq a)) s] -> bool
  (forall [^int i ^int j]
    (==> (and (<= 0 i) (< i j) (< j (seq-len s)))
         (and (valid-ord? (seq-get s i))
              (valid-ord? (seq-get s j))
              (<= (seq-get s i) (seq-get s j))))))

(defn ^pure bsearch-loop [^(array a) xs key ^i64 lo ^i64 hi] -> (Option i64)
  (requires (and (sorted? @xs)
                 (valid-ord? key)
                 (<= 0 lo) (<= lo hi) (<= hi (array-len xs))
                 (forall [^int k]
                   (==> (and (<= 0 k) (< k lo)) (< (seq-get @xs k) key)))
                 (forall [^int k]
                   (==> (and (<= hi k) (< k (array-len xs))) (> (seq-get @xs k) key)))))
  (ensures [res]
    (match res
      [(Some idx) (and (<= 0 idx) (< idx (array-len xs)) (= (seq-get @xs idx) key))]
      [(None)     (forall [^int k]
                    (==> (and (<= 0 k) (< k (array-len xs))) (!= (seq-get @xs k) key)))]))
  (decreases (- hi lo))
  (if (= lo hi)
    (None)
    (let [mid (+ lo (/ (- hi lo) 2))
          v (array-get xs mid)]
      (if (< v key)
        (bsearch-loop xs key (+ mid 1) hi)
        (if (> v key)
          (bsearch-loop xs key lo mid)
          (Some mid))))))
```

Because `bsearch-loop` guards its inputs with `(valid-ord? key)` and `(sorted? @xs)`, `poly.rs` proves the `else` branch implies `(= v key)` via trichotomy **soundly** for every `Ord` type—automatically trivial for `i64`/`str`/`bytes`, while requiring callers passing `f64` to prove `(not (nan? key))`!

---

## 6. Verification Strategy

1. **Float `NaN` soundness tests (`tests/verify_laws.rs`):**
   - Attempt to prove `(forall [^f64 x] (= x x))` and `(forall [^f64 x ^f64 y] (or (< x y) (= x y) (> x y)))` — **must fail** with `NaN` counterexample!
   - Confirm `(forall [^i64 x ^i64 y] (or (< x y) (= x y) (> x y)))` and `(forall [^bytes a ^bytes b] (==> (= a b) (= (hash a) (hash b))))` **succeed**.
   - Verify `bsearch-loop` polymorphically, then confirm calling it with `(/ 0.0 0.0)` fails `(valid-ord? key)` while calling it with `i64` requires zero extra assertions.
2. **Concrete law validation (`tests/verify_laws.rs`):**
   - Cross-check `Eq`/`Ord`/`Hash` laws on concrete SMT encodings of `i32`, `i64`, `f32`, `f64`, `bool`, `char`, `unit`, `str`, and `bytes`.
3. **`defaxiom` & `--audit-axioms` tests (`tests/verify_axioms.rs`):**
   - Confirm `--audit-axioms` reports transitive chains accurately, exits non-zero on unallowed `defaxiom`, exits zero when allowlisted via `--allow-axiom`, and ignores unreachable dead `defaxiom`s (while `--deny-axioms` rejects them).
   - Reject `defaxiom` without `:reason` or called from runtime code.
