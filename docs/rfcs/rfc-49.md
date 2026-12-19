# RFC-49: SMT Proof Certificate Reconstruction (Alethe to Wilo Kernel)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-20 (`docs/rfcs/rfc-20.md`), RFC-21 (`docs/rfcs/rfc-21.md`), RFC-22 (`docs/rfcs/rfc-22.md`), RFC-23 (`docs/rfcs/rfc-23.md`), RFC-48 (`docs/rfcs/rfc-48.md`)
- **Target:** Zero-dependency Alethe proof-log parser and kernel proof replayer (`src/verify/alethe.rs`) exposed via `wilo verify --kernel-check`, removing external SMT solvers from Wilo's TCB

---

## 1. Summary

RFC-48 defines a minimal, `< 1,500` LOC LCF-style proof kernel (`src/verify/kernel.rs`) that mints unforgeable `Theorem` values. However, asking users to write low-level `ProofScript` derivations by hand would negate the ergonomics of SMT-automated verification. Conversely, trusting an external solver's bare `unsat` verdict leaves `cvc5` or `z3` inside Wilo's Trusted Computing Base (TCB).

RFC-49 bridges the two via **`src/verify/alethe.rs`**: when invoked with **`wilo verify --kernel-check`**, Wilo requests a machine-checkable **Alethe** proof certificate from `cvc5` (and supports `z3` proof output via an Alethe-normalizing adapter), parses the S-expression proof log using Wilo's existing `std`-only S-expression reader (`src/sexpr.rs`), and replays every propositional, equality, arithmetic, bitvector, and datatype proof step through `src/verify/kernel.rs`. If any step fails reconstruction or relies on an unchecked `trust` hole, verification fails. The external SMT solver becomes a strictly untrusted proof *finder*.

### Goals
- Remove external SMT solvers (`cvc5`, `z3`) from Wilo's TCB whenever `--kernel-check` is enabled.
- Reuse Wilo's existing `std`-only `src/sexpr.rs` tokenizer/reader (zero third-party parser crates) to parse Alethe S-expression proof logs.
- Reconstruct the full theory suite used by Wilo's VC generator (RFC-20, RFC-21, RFC-22, RFC-23): propositional/CNF resolution, equality & congruence, LIA Farkas lemmas, fixed-width bitvectors (`BV32`/`BV64`), functional arrays, and algebraic datatypes.
- Reject solver `trust` / `hole` steps by default under `--kernel-check`, with clear diagnostics pinpointing the unsupported rule and VC span.
- Return a compact, kernel-native `ProofScript` (RFC-48) from every successful reconstruction so RFC-50 (`cert.rs`) can persist solver-free proof certificates.

### Non-Goals (Deferred to Future RFCs)
- Reconstructing non-linear real arithmetic (NRA) or IEEE-754 floating-point solver internals (such VCs either lower to bitvectors or must be explicitly marked as audited axioms under RFC-41).
- Supporting non-Alethe legacy formats like LFSC or Coq/Lean export backends.
- Implementing a proof minimizer/compressor beyond basic dead-step elimination during reconstruction.

---

## 2. Solver Invocation & Proof Acquisition

When `wilo verify --kernel-check` runs on a VC emitted by the SMT-LIB2 backend (RFC-20):

1. **Primary backend (`cvc5`, native Alethe):**
   ```sh
   cvc5 --lang=smt2 --produce-proofs \
        --proof-format-mode=alethe \
        --proof-granularity=theory-rewrite \
        --proof-alethe-res-pivots \
        --tlimit=<ms>
   ```
   - `--proof-alethe-res-pivots` requests explicit pivot annotations on `resolution` / `th_resolution` steps so reconstruction stays `O(clause_len)` without search.
   - `--proof-granularity=theory-rewrite` expands coarse rewrites into fine-grained arithmetic, bitvector, and datatype steps accepted by `kernel.rs`.
2. **Secondary backend (`z3`):**
   - Invoked with `smt.proof=true` (`(set-option :produce-proofs true)` and `(get-proof)`).
   - A small adapter inside `src/verify/alethe.rs` normalizes Z3's natural-deduction proof S-expressions (`unit-resolution`, `mp`, `monotonicity`, `trans`, `th-lemma`) into the same internal `AletheStep` IR before replaying through `kernel.rs`. Any Z3 rewrite step lacking an explicit witness (such as opaque `rewrite` or `th-lemma` without Farkas coefficients) is rejected under `--kernel-check` with a hint to run `--solver cvc5`.
3. **Subprocess isolation:** Invoked strictly via `std::process::Command` with piped `stdin`/`stdout`, bounded timeouts, and deterministic random seeds (`--seed=0`).

---

## 3. Parsing Alethe via `src/sexpr.rs`

Alethe proof logs are pure S-expression streams consisting of `(assume <id> <term>)`, `(step <id> <clause> :rule <name> [:premises (...)] [:args (...)])`, `(anchor :step <id> [:args (...)])`, and SMT-LIB2 `let` term-sharing binders (`@p1`, `@p2`, ...).

Because Wilo already has a fast, `std`-only S-expression parser (`src/sexpr.rs` + `src/lexer.rs`), `src/verify/alethe.rs` adds a thin SMT-LIB2 lexing mode (handling `:keyword` attributes, `|quoted symbols|`, `#x...`/`#b...` bitvector literals, and `! ... :named` sharing annotations) while reusing `SExpr` / `SExprKind` tree structures:

```rust
pub struct AletheProof {
    pub assumes: Vec<(String, TermId)>,
    pub steps: Vec<AletheStep>,
}

pub enum AletheStep {
    Step {
        id: String,
        clause: Vec<TermId>,
        rule: AletheRule,
        premises: Vec<String>,
        args: Vec<AletheArg>,
    },
    Anchor {
        step_id: String,
        bindings: Vec<(String, SortId)>,
        substeps: Vec<AletheStep>,
    },
}
```

### Term Sharing (`@pN` DAG Expansion)
SMT solvers aggressively share subterms via `(! term :named @p42)` or `let`-bindings to avoid exponential blowup. `src/verify/alethe.rs` interns every `@pN` directly into `Kernel`'s hash-consed `TermId` table in linear time—never textually unfolding shared terms.

---

## 4. Alethe-to-Kernel Reconstruction Rules

`src/verify/alethe.rs` translates each `AletheStep` into one or more primitive `kernel.rs` calls (`Theorem`), maintaining a map `HashMap<String, Theorem>` from Alethe step IDs to checked theorems:

| Alethe Rule | Reconstruction in `src/verify/kernel.rs` |
| :--- | :--- |
| `assume` | Matches one of the exact VC assertion formulas (or negated VC goal) via `Kernel::assume`; rejects any `assume` not present in the original SMT query! |
| `resolution`, `th_resolution` | Repeated `Kernel::resolve(pivot)` using explicit `:args` pivots (or single-pass complementary literal scan). |
| `true`, `false`, `not_not`, `and`, `or`, `implies`, `equiv`, `ite_*`, `cnf_*` | Expanded to 1–4 primitive propositional steps (`AndElim`, `OrIntro`, `Resolve`, `Tautology`). |
| `refl`, `symm`, `trans`, `cong`, `eq_transitive`, `eq_congruent` | Direct 1-to-1 calls to `Kernel::refl`, `sym`, `trans`, `cong`. |
| `la_generic`, `lia_generic` | Parses rational/integer Farkas coefficients from `:args`, clears denominators into non-negative `BigInt` weights, and calls `Kernel::farkas_lia` (+ `int_tighten` for strict `<` on `Int`). |
| `la_disequality`, `la_totality`, `la_tautology` | Reduced to `Tautology` + `FarkasLia`. |
| `bv_const`, `bv_bitblast`, `bv_simp` | Dispatched to `Kernel::bv_const_eval`, `bv_mod_arith`, and `bv_bit_eq` (with sub-proofs per bit for `BV32`/`BV64` arithmetic, shifts, and wrap/extend ops from RFC-21). |
| `array_read_over_write_*` | Direct calls to `Kernel::select_store_same` / `select_store_diff`. |
| `dt_injective`, `dt_clash`, `dt_split`, `dt_cycle` | Direct calls to `Kernel::adt_injective`, `adt_disjoint`, `adt_exhaustive`, `adt_acyclic`. |
| `forall_inst`, `sko_forall`, `bind` (`anchor`) | `Kernel::forall_inst`, `forall_intro`, and scoped `anchor` subproof discharge (`implies_intro` / `cong` under binders). |
| `hole`, `trust`, `trust_farkas`, unknown rule | **Rejected immediately** with `KernelCheckError::UntrustedStep { step_id, rule }`. Never silently accepted! |

### Critical Query-Binding Check (Preventing Assumption Smuggling)
A buggy or adversarial solver could emit a valid proof of `false` by introducing a fabricated `(assume h_fake false)`. Before replaying, `alethe.rs` builds the exact set `expected_assumptions: HashSet<TermId>` directly from the VC's own `Kernel`-interned premises and negated goal. Every top-level Alethe `assume` must match an element of `expected_assumptions`, and the final step must derive the empty clause `(cl)` (`false`) with zero unclosed `anchor` scopes.

### Dead-Step Pruning & `ProofScript` Recording
As `alethe.rs` replays steps through `Kernel`, it records only the kernel steps reachable backward from the final `(cl)` theorem into a compact `ProofScript` (RFC-48). Typically `30%–70%` of solver search lemmas are dead branches and are dropped before serialization in RFC-50.

### Alternatives Considered
1. **Using an external Alethe checker binary (`carcara`):**
   - `carcara` is a mature Rust Alethe checker, but invoking or embedding it violates Wilo's zero-dependency invariant, adds an external tool to every user's toolchain, and still leaves a gap between Alethe's SMT-LIB semantics and Wilo's RFC-48 `Theorem` / RFC-50 `.wilo.proof` kernel format.
2. **LFSC or Lean/Coq proof export:**
   - Requires installing a separate proof assistant runtime to check VCs; Alethe's S-expression syntax plugs directly into `src/sexpr.rs` and `src/verify/kernel.rs`.

---

## 5. CLI & Compiler Module Impacts

- **`src/verify/alethe.rs` (new):** SMT solver proof-flag orchestration, Alethe S-expression parser built on `src/sexpr.rs`, Z3 normalizer, rule-by-rule `kernel.rs` replayer, and dead-step pruner.
- **`src/main.rs`:** Adds `--kernel-check` flag to `wilo verify` (composes with `--solver cvc5|z3`, `--emit-proof <path>`, `--validate-lower`, and `--validate-wat`).
- **Diagnostics:** On failure, prints the exact Wilo function/VC name, source span, Alethe step ID, failing rule, and whether the failure was a solver `trust` step vs. an invalid proof step.

---

## 6. End-to-End Example

```clojure
;; examples/verified_abs_diff.wilo
(defn abs-diff [^i64 a ^i64 b] -> i64
  (requires (and (>= a 0) (>= b 0)))
  (ensures (and (>= result 0) (<= result (+ a b))))
  (if (>= a b) (- a b) (- b a)))
```

Running:

```sh
wilo verify --kernel-check examples/verified_abs_diff.wilo
```

1. `src/verify/` emits the SMT-LIB2 VC for `abs-diff` and invokes `cvc5 --produce-proofs --proof-format-mode=alethe ...`.
2. `cvc5` returns `unsat` followed by an Alethe proof log (excerpt):
   ```lisp
   (assume a0 (and (>= a 0) (>= b 0)))
   (assume a1 (not (and (>= result 0) (<= result (+ a b)))))
   (step t4 (cl (>= a 0)) :rule and :premises (a0) :args (0))
   (step t9 (cl (not (>= a b)) (= result (- a b))) :rule implies_elim :premises (a2))
   (step t15 (cl) :rule la_generic :premises (t4 t9 t12) :args (1 1 1))
   ```
3. `src/verify/alethe.rs` parses the log via `src/sexpr.rs`, checks `a0`/`a1`/`a2` against the VC's expected assumptions, replays `t4`..`t15` through `src/verify/kernel.rs`, and prints:
   ```text
   [OK] abs-diff (2 VCs): solver=cvc5 (14 ms), kernel-check=PASS (1.1 ms, 29 kernel steps, 0 axioms)
   ```

---

## 7. Verification Strategy

1. **Adversarial & corruption tests (`tests/verify_alethe.rs`):**
   - Mutate a valid Alethe proof log by (a) flipping a Farkas coefficient, (b) injecting an extra `(assume fake false)`, (c) replacing a step with `:rule trust`, (d) dropping a resolution premise, and (e) unbalancing an `anchor` scope—verify every mutation is rejected by `alethe.rs` + `kernel.rs`.
2. **Theory reconstruction coverage:**
   - End-to-end `--kernel-check` tests over Wilo contracts exercising LIA, `BV32`/`BV64` bitwise arithmetic (RFC-21), arrays (RFC-22), recursive ADTs (`Option`, `List`), and quantified invariants (RFC-23).
   - Graceful skip/fallback when `cvc5` is not installed on `PATH`, while running all offline parsed-Alethe fixture tests unconditionally in `cargo test`.
3. **Performance target:**
   - Assert kernel reconstruction time stays `< 10%` of SMT solving time across the standard verification suite.
