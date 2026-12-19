# RFC-31: Lemmas (`deflemma`), Explicit Proof Blocks (`assert-by`), and Equational `calc` Chains

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-16 (`docs/rfcs/rfc-16.md`), RFC-19 (`docs/rfcs/rfc-19.md`), RFC-29 (`docs/rfcs/rfc-29.md`)
- **Target:** Ghost proof infrastructure (`src/verify/proof.rs`) adding `deflemma`, `assert-proof`, scoped `assert-by`, and equational/order `(calc ...)` chains with zero runtime footprint

---

## 1. Summary

Automated SMT solving handles local arithmetic, array bounds, and unfolded definitions effortlessly, but struggles with non-trivial algebraic identities (e.g., `append` associativity, AVL height bounds, HAMT bitmap popcount properties) where the solver needs structured human guidance. Without modular proof constructs, users resort to brittle global axioms or giant functions that time out the solver.

RFC-31 introduces Wilo's core proof language in `src/verify/proof.rs` (inspired by Dafny, Verus, and F\*):

1. **`deflemma`:** Top-level ghost theorems `(deflemma name [params] (requires ...) (ensures ...) (decreases ...) proof-body...)` verified once (with mandatory termination checking via RFC-29) and callable as zero-cost hint invocations `(lemma-name args...)` inside proofs and regular functions.
2. **`(assert-proof pred)`:** A ghost assertion checked at a specific program point and then added to the subsequent path condition `Γ`—distinct from runtime `(assert cond)` which emits a Wasm trap.
3. **`(assert-by pred proof-body...)`:** A scoped proof block proving `pred` using `proof-body...`, after which **only** `pred` is exported into the enclosing SMT context, preventing intermediate lemma calls, case splits, and reveals (RFC-33) from polluting the outer solver state.
4. **`(calc op e1 (by ...) e2 (by ...) e3)`:** Readable step-by-step equational and order-relation proof chains supporting `=`, `<=`, `<`, `>=`, `>`, `==>`, and `<=>`, desugared into scoped pairwise VCs plus transitivity.

### Goals
- Keep proofs **100% erased** before `src/lower/`—zero runtime instructions, zero WasmGC types, zero impact on `wilo build` output.
- Enforce soundness rigorously: every `deflemma` must be pure, ghost, and proven terminating (RFC-29), eliminating circular proofs.
- Make solver performance predictable through `assert-by` scope isolation so large proofs scale linearly rather than exponentially.
- Allow calling lemmas directly inside executable `defn` bodies (and `letrec` loops) without changing runtime control flow or tail-call positions.

### Non-Goals
- Interactive tactic notebooks or LCF-style proof kernels (Wilo relies on SMT-backed structured proofs).
- Automated induction generation (covered by RFC-32 `(by-induction ...)`).
- Ambient/broadcast lemmas automatically injected into every SMT query without explicit invocation (deferred to a future RFC once trigger profiling from RFC-33 matures).

---

## 2. Language Surface

### 2.1 Top-Level Lemmas (`deflemma`)

```clojure
(deflemma append-assoc [^List a ^List b ^List c]
  (ensures (= (append (append a b) c) (append a (append b c))))
  (decreases a)
  (match a
    [(Nil) nil]
    [(Cons _ tail) (append-assoc tail b c)]))
```

- **Return type:** Always implicitly `unit` (`nil`). A `deflemma` never returns a runtime value and may not be called where a non-`unit` value is expected.
- **Ghost parameters & types:** Parameters may have specification-only types (`int`, `Seq`, `Set`, `Map` from RFC-16/23) as well as regular runtime types (`i64`, `(List a)`, `(OrdMap k v)`). Type parameters are polymorphic via standard HM generalization.
- **Mandatory termination:** Every recursive or mutually recursive `deflemma` **must** pass RFC-29 termination checking. An ill-founded recursive lemma could trivially prove `false`.
- **Body expressions:** A `deflemma` body runs in **proof mode**: it may contain `match`, `if`, `let`, `let-ghost`, `do`, `assert-proof`, `assert-by`, `calc`, `reveal` (RFC-33), and calls to other `deflemma`s. It may **not** perform runtime I/O or allocate/mutate `bytes-builder`.
- **Calling a lemma:** Calling `(lemma-name e1 ... en)` in a `defn`, `letrec`, or another `deflemma`:
  1. Checks `lemma-name`'s `(requires ...)` preconditions under the current path condition `Γ`.
  2. Assumes `lemma-name`'s `(ensures ...)` postconditions (with parameters substituted by `e1 ... en`) into `Γ` for subsequent expressions.
  3. Evaluates to ghost `unit` (`nil`) and is completely erased before `src/lower/`.

*(Note: When calling a `deflemma` inside a runtime `defn`, arguments `e1 ... en` are evaluated in ghost/spec mode—they must be pure and are erased along with the call, never executed at runtime.)*

### 2.2 Ghost Assertions: `assert-proof` and `assert-by`

```clojure
;; Simple milestone assertion: checked here, then assumed afterwards
(assert-proof (>= (+ x y) 0))

;; Scoped proof block: intermediate hints stay local; only `pred` escapes
(assert-by (= (append (append xs ys) zs) (append xs (append ys zs)))
  (append-assoc xs ys zs))
```

- **`(assert-proof pred)`:**
  - Checks `Γ ⊢ pred` (emits a VC).
  - Adds `pred` to `Γ` for the remainder of the lexical block (equivalent to a cut rule).
  - Erased to no-op before lowering (unlike `(assert cond)`, which remains a runtime trap unless proved dead).
- **`(assert-by pred proof-body...)`:**
  - Forks a child proof environment `Γ_child = Γ`.
  - Verifies `proof-body...` inside `Γ_child`, accumulating any local `let-ghost`, `match` case splits, lemma calls, `reveal`s, and `assert-proof`s into `Γ_child'`.
  - Checks `Γ_child' ⊢ pred`.
  - **Discards** `Γ_child'` and extends the outer environment with **only** `Γ ∪ {pred}`.
  - Inside `wilo verify`, each `assert-by` may optionally be dispatched as an isolated solver sub-query (`push`/`pop` or separate VC), dramatically shrinking the quantifier footprint seen by later assertions.

### 2.3 Equational and Relational Chains (`calc`)

`(calc rel e0 [justification0] e1 [justification1] ... en)` proves `(rel e0 en)` by proving each adjacent step `(rel_i e_i e_{i+1})` in an isolated `assert-by` scope and chaining them via transitivity:

```clojure
(calc =
  (rev (append (Cons x xs) ys))
  (by (assert-proof (= (append (Cons x xs) ys) (Cons x (append xs ys)))))
  (rev (Cons x (append xs ys)))
  (append (rev (append xs ys)) (Cons x (Nil)))
  (by (rev-append xs ys))
  (append (append (rev ys) (rev xs)) (Cons x (Nil)))
  (by (append-assoc (rev ys) (rev xs) (Cons x (Nil))))
  (append (rev ys) (append (rev xs) (Cons x (Nil))))
  (append (rev ys) (rev (Cons x xs))))
```

**Supported top-level relations and step weakening:**

| Top-level `calc` relation | Allowed per-step overrides (`(step op (by ...))`) | Transitivity Result |
| :--- | :--- | :--- |
| `=` | `=` | `(= e0 en)` |
| `<=` | `<=`, `<`, `=` | `(<= e0 en)` |
| `<` | `<`, `<=`, `=` (at least one `<` step required) | `(< e0 en)` |
| `>=` | `>=`, `>`, `=` | `(>= e0 en)` |
| `>` | `>`, `>=`, `=` (at least one `>` step required) | `(> e0 en)` |
| `==>` | `==>`, `<=>`, `=` | `(==> e0 en)` |
| `<=>` | `<=>`, `=` | `(<=> e0 en)` |

- A justification `(by proof-body...)` between `e_i` and `e_{i+1}` is optional; when omitted, the step is proved directly by SMT (`(assert-by (rel e_i e_{i+1}))`).
- A per-step weaker/stronger operator may be written as `(<= (by ...))` or `(= (by ...))` when mixing `=` with `<=`/`<` (e.g., algebraic rewriting followed by an inequality step).
- After all `n` steps succeed, `(calc rel e0 ... en)` adds `(rel e0 en)` to the enclosing context `Γ` (and discards all per-step `(by ...)` hints).

---

## 3. Desugaring & Verification Architecture (`src/verify/proof.rs`)

### 3.1 `calc` Desugaring

`src/verify/proof.rs` lowers `(calc rel e0 j0 e1 ... j_{n-1} en)` directly into structured `VerifyIR` proof statements:

```clojure
(do
  (assert-by (rel_0 e0 e1) j0)
  (assert-by (rel_1 e1 e2) j1)
  ...
  (assert-by (rel_{n-1} e_{n-1} en) j_{n-1})
  (assert-proof (rel e0 en)))
```

Because each step is an isolated `assert-by`, the final `(assert-proof (rel e0 en))` sees only the `n` clean step facts `(rel_i e_i e_{i+1})` and closes immediately by transitivity—while failing steps pinpoint the exact broken link `e_i ⊬ e_{i+1}` with line-accurate spans.

### 3.2 Erasure Guarantees (`src/verify/erase.rs`)

Before `src/lower/` runs:
- All top-level `deflemma` declarations are removed from the program.
- Inside `defn` / `fn` / `letrec` / `do` / `let` / `match` bodies:
  - `assert-proof`, `assert-by`, `calc`, and calls to `deflemma` are removed from statement prefixes.
  - If a proof form appears as the *only* expression in a `unit`-returning branch (e.g., `(if p (do (my-lemma x) nil) nil)`), it simplifies to `Expr::NilLit`.
  - Tail position of the final runtime expression is completely preserved.

---

## 4. Compiler Module Impacts

1. **`src/ast.rs` & `src/parser.rs`:**
   - Add `TopLevel::DefLemma(DefLemma)`.
   - Add `Expr::AssertProof`, `Expr::AssertBy`, and `Expr::Calc` (with `CalcRel` and `CalcStep`).
2. **`src/typecheck/infer.rs`:**
   - Typecheck `deflemma` as a polymorphic `unit`-returning ghost item (disallowed in runtime value positions; cannot be captured as a first-class closure).
   - Typecheck `assert-proof`, `assert-by`, and `calc` expressions in spec/proof mode; verify `calc` step compatibility (e.g., `<` chain contains at least one strict `<` step, all `e_i` share a single type satisfying `Ord` for inequalities or `bool` for `==>`/`<=>`).
3. **`src/verify/proof.rs` (new):**
   - Validates proof-mode purity (no I/O, no runtime `bytes-builder` calls).
   - Lowers `calc` chains into isolated `assert-by` steps with per-step spans.
   - Tracks `deflemma` signatures and manages `assert-by` VC scoping.
4. **`src/verify/termination.rs`:** Include `deflemma` in SCC termination verification.
5. **`src/verify/vcgen.rs` & `src/verify/erase.rs`:** Emit lemma-call precondition checks + postcondition assumptions; erase all proof forms before `src/lower/`.

---

## 5. End-to-End Example

```clojure
;; Run verification: wilo verify examples/list_proofs.wilo
;; Run executable:   wilo run examples/list_proofs.wilo

(deftype List [a]
  (Nil)
  (Cons a (List a)))

(defspec append [^(List a) xs ^(List a) ys] -> (List a)
  (match xs
    [(Nil) ys]
    [(Cons h t) (Cons h (append t ys))]))

(defspec rev [^(List a) xs] -> (List a)
  (match xs
    [(Nil) (Nil)]
    [(Cons h t) (append (rev t) (Cons h (Nil)))]))

(deflemma append-nil-right [^(List a) xs]
  (ensures (= (append xs (Nil)) xs))
  (decreases xs)
  (match xs
    [(Nil) nil]
    [(Cons _ t) (append-nil-right t)]))

(deflemma append-assoc [^(List a) xs ^(List a) ys ^(List a) zs]
  (ensures (= (append (append xs ys) zs) (append xs (append ys zs))))
  (decreases xs)
  (match xs
    [(Nil) nil]
    [(Cons _ t) (append-assoc t ys zs)]))

(deflemma rev-append [^(List a) xs ^(List a) ys]
  (ensures (= (rev (append xs ys)) (append (rev ys) (rev xs))))
  (decreases xs)
  (match xs
    [(Nil)
     (calc =
       (rev (append (Nil) ys))
       (rev ys)
       (by (append-nil-right (rev ys)))
       (append (rev ys) (Nil))
       (append (rev ys) (rev (Nil))))]
    [(Cons h t)
     (calc =
       (rev (append (Cons h t) ys))
       (rev (Cons h (append t ys)))
       (append (rev (append t ys)) (Cons h (Nil)))
       (by (rev-append t ys))
       (append (append (rev ys) (rev t)) (Cons h (Nil)))
       (by (append-assoc (rev ys) (rev t) (Cons h (Nil))))
       (append (rev ys) (append (rev t) (Cons h (Nil))))
       (append (rev ys) (rev (Cons h t))))]))

(defn ^total rev-rev-id [^(List a) xs] -> (List a)
  (ensures [res] (= res xs))
  (assert-by (= (rev (rev xs)) xs)
    (rev-involutive xs))
  xs)

(deflemma rev-involutive [^(List a) xs]
  (ensures (= (rev (rev xs)) xs))
  (decreases xs)
  (match xs
    [(Nil) nil]
    [(Cons h t)
     (calc =
       (rev (rev (Cons h t)))
       (rev (append (rev t) (Cons h (Nil))))
       (by (rev-append (rev t) (Cons h (Nil))))
       (append (rev (Cons h (Nil))) (rev (rev t)))
       (by (rev-involutive t))
       (append (Cons h (Nil)) t)
       (Cons h t))]))

(defn main []
  (println "RFC31_OK"))
```

---

## 6. Verification Strategy

1. **Proof soundness tests (`tests/verify_proofs.rs`):**
   - Verifies `append-nil-right`, `append-assoc`, `rev-append`, and `rev-involutive` pass `wilo verify`.
   - Rejects circular / non-terminating `deflemma` (e.g., `(deflemma bad [] (ensures false) (bad))`).
   - Rejects calling a `deflemma` when its `(requires ...)` precondition does not hold.
   - Verifies `assert-by` scope isolation: an intermediate fact proved *inside* `assert-by` is NOT available after the `assert-by` exits (only the stated goal escapes).
   - Verifies `calc` reports exact span of a broken step `e_i -> e_{i+1}`, and rejects `<` chains with only `<=`/`=` steps.
   - Rejects passing a `deflemma` as a first-class function value or performing I/O (`println`) inside `deflemma`/`assert-by`.
2. **Erasure & codegen tests:**
   - Confirms `deflemma`, `assert-proof`, `assert-by`, and `calc` emit zero WAT functions or instructions, and `examples/list_proofs.wilo` compiles cleanly and prints `RFC31_OK` in `wasmtime`.
