# RFC-33: Quantifier Triggers (`:pattern`), Opaque Definitions (`opaque` / `reveal`), and Solver Profiling

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-15 (`docs/rfcs/rfc-15.md`), RFC-16 (`docs/rfcs/rfc-16.md`), RFC-20 (`docs/rfcs/rfc-20.md`), RFC-26 (`docs/rfcs/rfc-26.md`)
- **Target:** SMT predictability and scalability controls: `:pattern` multi-triggers with matching-loop lints, `^opaque` definitions with scoped `(reveal ...)`, and `wilo verify --profile` solver diagnostics

---

## 1. Summary

As verified Wilo codebases grow beyond small functions to full persistent data structures (`std/vec.wilo`, `std/ordmap.wilo`, `std/hashmap.wilo`), the primary verification bottleneck is not expressiveness—it is **SMT solver instability** caused by uncontrolled quantifier instantiation (E-matching storms, matching loops, and irrelevant recursive definitions leaking into every query).

RFC-33 provides three interlocking mechanisms that make large-scale verification fast, deterministic, and debuggable (following battle-tested techniques from Z3, Dafny, Verus, and F\*):

1. **Explicit quantifier triggers (`:pattern`):** Optional trigger and multi-trigger annotations on `(forall ...)` and `(exists ...)`, emitted directly as SMT-LIB2 `(! ... :pattern (...))`, paired with compile-time **trigger well-formedness and matching-loop lints**.
2. **Opaque definitions (`^opaque` & `reveal`):** Marking a `defspec` or `^pure` `defn` with `^opaque` hides its defining axiom from the solver by default, exposing only its uninterpreted symbol and signature/contract. Proofs selectively open the body inside a local scope via `(reveal fn-name)` (and `(reveal-with-fuel fn-name k)`), preventing unrelated complex definitions from blowing up solver search space.
3. **Solver profiling (`wilo verify --profile`):** Zero-dependency instrumentation of Z3/cvc5 statistics (`--profile`, `--profile-json`) reporting per-VC wall-clock time, `rlimit` consumption, fuel usage, and the top quantifier instantiations mapped directly back to Wilo source spans.

### Goals
- Give verification engineers precise control over E-matching triggers and definition visibility without dropping down to raw SMT-LIB2.
- Catch common matching loops (e.g., trigger `f(x)` whose body creates `f(x + 1)`) at compile time with actionable warnings before the solver hits `rlimit`.
- Ensure `(reveal fn)` respects lexical proof scoping (especially inside RFC-31's `assert-by` and `calc` steps) so revealed bodies never leak into enclosing proofs.
- Keep profiling `std`-only by parsing SMT-LIB2 `(get-info :all-statistics)` / Z3 trace output directly from the solver subprocess already managed in `src/verify/smt/`.

### Non-Goals
- Replacing E-matching with MBQI or higher-order unification by default (users can still pass `--solver` flags for experimentation).
- Automatic global opacity inference (users explicitly mark heavy specs `^opaque`).
- IDE GUI flamegraphs (JSON output from `--profile-json` enables external visualization tools).

---

## 2. Quantifier Triggers (`:pattern`) & Matching-Loop Lints

### 2.1 Syntax

Both `forall` and `exists` (RFC-15) accept one or more `:pattern` clauses immediately after the binder vector:

```clojure
;; Single trigger: instantiate whenever `(array-get a i)` appears in the E-graph
(forall [^i64 i]
  (:pattern (array-get a i))
  (==> (and (<= 0 i) (< i (array-len a)))
       (>= (array-get a i) 0)))

;; Multi-trigger (all terms in one `:pattern` must match simultaneously)
(forall [^i64 i ^i64 j]
  (:pattern (array-get a i) (array-get a j))
  (==> (and (<= 0 i) (< i j) (< j (array-len a)))
       (<= (array-get a i) (array-get a j))))

;; Alternative triggers (multiple `:pattern` clauses act as OR)
(forall [^i64 k]
  (:pattern (map-contains? m k))
  (:pattern (map-get m k))
  (==> (map-contains? m k) (>= (map-get m k) 0)))
```

### 2.2 SMT-LIB2 Emission (`src/verify/smt/`)

Each `:pattern` clause lowers directly to an SMT-LIB2 `:pattern` annotation, with a deterministic `:qid` (quantifier identifier) encoding the Wilo source file, function, and line number so `--profile` can attribute instantiations back to source code:

```smt2
(forall ((i Int))
  (! (=> (and (<= 0 i) (< i (array_len a)))
         (>= (array_get a i) 0))
     :pattern ((array_get a i))
     :qid |wilo:ordmap.wilo:42:5|))
```

When no explicit `:pattern` is provided, Wilo automatically selects conservative candidate triggers using standard heuristics (preferring uninterpreted/spec function applications and `array-get`, avoiding bare arithmetic operators `+`, `-`, `*`, `<`), and emits a diagnostic note if no valid trigger exists.

### 2.3 Trigger Well-Formedness & Matching-Loop Lints

Checked in `src/verify/smt/` (and `src/verify/proof.rs`) before invoking the solver:

| Lint / Error | Condition | Severity |
| :--- | :--- | :--- |
| `E-TRIG-001` | A `:pattern` group fails to mention **every** bound variable of the enclosing `forall`/`exists`. | Error |
| `E-TRIG-002` | A trigger term is a bare bound variable `x` or a theory-interpreted arithmetic/boolean operator (`+`, `-`, `*`, `<`, `=`, `and`, `not`) at top level. | Error |
| `W-TRIG-003` | **Direct matching loop:** Trigger term `f(t1, ..., tn)` occurs in the quantifier body applied to a strictly larger/shifted argument expression (e.g., trigger `(f x)` with body containing `(f (+ x 1))`). | Warning (error under `--deny-warnings`) |
| `W-TRIG-004` | **No automatic trigger found:** Quantifier has no `:pattern` and contains only interpreted arithmetic; solver must fall back to heuristic matching. | Warning |

*Remediation hint for `W-TRIG-003`:* Suggest rewriting `(forall [x] (:pattern (f x)) (= (f (+ x 1)) ...))` to trigger on the larger term `(:pattern (f (+ x 1)))` or using a dedicated trigger wrapper function.

---

## 3. Opaque Definitions (`^opaque`) and Scoped `reveal`

### 3.1 Marking Definitions Opaque

Any `defspec` (RFC-16) or `^pure` `defn` (RFC-13) may carry the `^opaque` modifier:

```clojure
(defspec ^opaque valid-avl-node? [^(OrdNode k v) node] -> bool
  (match node
    [(Empty) true]
    [(Node k v h l r)
     (and (valid-avl-node? l)
          (valid-avl-node? r)
          (<= (abs (- (node-height l) (node-height r))) 1)
          (= h (+ 1 (max (node-height l) (node-height r)))))]))
```

- When `valid-avl-node?` is `^opaque`:
  - Its SMT function symbol `(declare-fun valid_avl_node ...)` and any explicit `(ensures ...)` summary remain visible everywhere.
  - Its **defining body axiom** is guarded by a fresh boolean fuel/reveal gate constant `reveal_valid_avl_node : Bool` (distinct from normal `--fuel` unrolling):
    ```smt2
    (assert (=> reveal_valid_avl_node
                (forall ((node OrdNode))
                  (! (= (valid_avl_node node) <body...>)
                     :pattern ((valid_avl_node node))
                     :qid |wilo:def:valid-avl-node?|))))
    ```
  - By default, `reveal_valid_avl_node` is **not** asserted, so E-matching never unfolds `valid-avl-node?` unless explicitly requested.

### 3.2 Scoped `(reveal ...)` and `(reveal-with-fuel ...)`

Inside a proof block (`deflemma`, `assert-by`, `calc` `(by ...)`, or `defn` ghost statement):

```clojure
(assert-by (valid-avl-node? (Empty))
  (reveal valid-avl-node?))

(assert-by (= (pow2 4) 16)
  (reveal-with-fuel pow2 5))
```

- **`(reveal f1 f2 ...)`:** Adds `(= reveal_f1 true)` (and `reveal_f2`, ...) to the **current local path condition `Γ`**.
  - Inside `(assert-by P (reveal f) ...)`, `reveal_f` is asserted inside the child `push`/`pop` scope and disappears automatically when `assert-by` exits!
  - Inside a `defn` or `deflemma` top-level body, `(reveal f)` remains active until the end of that lexical block (`let`/`do`/`match` arm/function).
- **`(reveal-with-fuel f k)`:** Simultaneously reveals an `^opaque` recursive `defspec` `f` and grants local fuel `k` (RFC-26) within the current scope without raising global `--fuel` for the entire module.
- **Erasure:** `^opaque`, `(reveal ...)`, and `(reveal-with-fuel ...)` are strictly ghost constructs erased before `src/lower/`.

---

## 4. Solver Profiling (`wilo verify --profile`)

### 4.1 CLI Flags

```sh
wilo verify --profile std/ordmap.wilo
wilo verify --profile --rlimit 2000000 --top-qids 10 std/hashmap.wilo
wilo verify --profile-json target/verify-profile.json std/ordmap.wilo
```

- **`--profile`:** Prints a human-readable summary table after verification (and especially on timeout / `rlimit` exhaustion).
- **`--profile-json <path>`:** Writes structured JSON with per-VC timing, `rlimit` counts, solver status (`unsat`, `sat`, `unknown`, `rlimit`), and top-N instantiated `:qid`s mapped to Wilo file/line/column.
- **`--top-qids <N>`:** Number of hottest quantifiers to report per slow VC (default `5`).

### 4.2 Sample Profile Output

```text
Verification Profile (solver: z3 4.13.0, fuel: 2, rlimit: 1000000)
---------------------------------------------------------------------------
VC                                  Status   Time(ms)   RLimit    Top QID
---------------------------------------------------------------------------
ordmap-balance (ensures @ L142)     ok         412.3    684210    wilo:ordmap.wilo:28:3 (14,208 insts)
ordmap-insert (ensures @ L210)      ok          89.4    142010    wilo:def:bst-keys (2,104 insts)
ordmap-remove (ensures @ L285)      rlimit    1840.2   1000000    wilo:ordmap.wilo:51:5 (98,412 insts)  <-- MATCHING LOOP?
---------------------------------------------------------------------------
Hottest Quantifiers (ordmap-remove @ L285):
  1. 98,412 insts  ordmap.wilo:51:5   (forall [k] (==> (bst-contains? t k) ...))  [auto-trigger]
  2.  4,119 insts  ordmap.wilo:19:1   defspec `valid-avl-node?` [not opaque]
  Hint: Add explicit `:pattern` at ordmap.wilo:51:5 or mark `valid-avl-node?` as `^opaque`.
```

### 4.3 Implementation (`src/verify/smt/`)

Without adding any Rust crate dependencies (`std`-only):
- Emit `(set-option :smt.qi.profile true)` (Z3) or `(get-info :all-statistics)` after each `(check-sat)` when `--profile` is active.
- Maintain a `HashMap<String, QidOrigin>` mapping every emitted `:qid` string to `(file, span, kind, source_snippet)` during SMT emission.
- Parse Z3's `quantifier_instances` / `:rlimit-count` statistics via a small `std` S-expression / line parser in `src/verify/smt/profile.rs`.

---

## 5. Compiler Module Impacts

1. **`src/ast.rs` & `src/parser.rs`:**
   - Add `patterns: Vec<Vec<Spanned<Expr>>>` to `Expr::Forall` and `Expr::Exists`.
   - Add `is_opaque: bool` modifier (`^opaque`) to `DefSpec` and `Defn`.
   - Add `Expr::Reveal { names: Vec<Spanned<String>>, fuel: Option<u32> }`.
2. **`src/typecheck/infer.rs`:** Typecheck `:pattern` expressions in the quantifier's bound-variable environment; verify `reveal` targets exist and are `defspec` or `^pure` `defn`.
3. **`src/verify/smt/`:**
   - Emit `:pattern` and `:qid` annotations; run trigger well-formedness and matching-loop lints (`E-TRIG-001`, `E-TRIG-002`, `W-TRIG-003`, `W-TRIG-004`).
   - Emit `reveal_<name>` gate predicates for `^opaque` definitions and assert them inside `vcgen.rs` scopes on `(reveal ...)`.
   - Add `src/verify/smt/profile.rs` for `--profile` / `--profile-json` collection and reporting.
4. **`src/main.rs`:** Wire `--profile`, `--profile-json`, and `--top-qids` flags into `wilo verify`.

---

## 6. End-to-End Example

```clojure
;; Run verification: wilo verify --profile examples/opaque_triggers.wilo
;; Run executable:   wilo run examples/opaque_triggers.wilo

(defspec ^opaque all-positive? [^(array i64) a] -> bool
  (forall [^i64 i]
    (:pattern (array-get a i))
    (==> (and (<= 0 i) (< i (array-len a)))
         (> (array-get a i) 0))))

(defn ^total first-is-positive [^(array i64) a] -> bool
  (requires (> (array-len a) 0)
            (all-positive? a))
  (ensures [res] (= res true))
  ;; `all-positive?` stays opaque outside this scoped proof block
  (assert-by (> (array-get a 0) 0)
    (reveal all-positive?))
  (> (array-get a 0) 0))

;; Downstream caller relies on `all-positive?` abstractly without ever unfolding its quantifier
(defn ^total check-pair [^(array i64) a ^(array i64) b] -> bool
  (requires (> (array-len a) 0)
            (> (array-len b) 0)
            (all-positive? a)
            (all-positive? b))
  (ensures [res] (= res true))
  (and (first-is-positive a) (first-is-positive b)))

(defn main []
  (assert (check-pair (array 1 2 3) (array 4 5)))
  (println "RFC33_OK"))
```

---

## 7. Verification Strategy

1. **Trigger & lint tests (`tests/verify_triggers.rs`):**
   - Verifies `:pattern` and multi-trigger `:pattern` emit exact SMT-LIB2 `(! ... :pattern (...) :qid |...|)` under `--emit-smt2`.
   - Rejects unbound variables (`E-TRIG-001`) and bare variable / arithmetic-root triggers (`E-TRIG-002`).
   - Emits matching-loop warning (`W-TRIG-003`) on `(forall [^int x] (:pattern (f x)) (= (f (+ x 1)) (f x)))` and accepts fixed `(:pattern (f (+ x 1)))`.
2. **Opaque & reveal tests (`tests/verify_opaque.rs`):**
   - Confirms an `^opaque` `defspec` cannot be proved by unfolding without `(reveal ...)`.
   - Confirms `(assert-by P (reveal f))` succeeds and that `f` returns to opaque immediately after `assert-by`.
   - Confirms `(reveal-with-fuel f 4)` unfolds 4 steps locally while global `--fuel 1` stays intact.
3. **Profiling tests:**
   - Runs `wilo verify --profile --profile-json` on an intentional slow quantifier benchmark and verifies `rlimit`, `Time(ms)`, and top `:qid` source locations match the expected line numbers.
   - Confirms `examples/opaque_triggers.wilo` compiles to identical `.wat` and prints `RFC33_OK` in `wasmtime`.
