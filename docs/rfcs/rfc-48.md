# RFC-48: Minimal `std`-Only Proof Kernel and Independent Proof-Object Checker (`src/verify/kernel.rs`)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-12 (`docs/rfcs/rfc-12.md`), RFC-15 (`docs/rfcs/rfc-15.md`), RFC-22 (`docs/rfcs/rfc-22.md`), RFC-31 (`docs/rfcs/rfc-31.md`)
- **Target:** A tiny, auditable, zero-dependency Rust LCF-style proof kernel (`src/verify/kernel.rs`, `< 1,500` LOC) with an unforgeable `Theorem` type for independent proof checking

---

## 1. Summary

Wilo's verification pipeline (RFC-15, RFC-20, RFC-22) discharges verification conditions (VCs) by invoking external SMT solvers (`z3`, `cvc5`). While modern SMT solvers are extraordinarily capable proof *finders*, they are large C++ codebases (`300k–1M+` LOC) that periodically exhibit soundness bugs in theory combination, bitvector rewriting, or quantifier instantiation. Treating the SMT solver as part of Wilo's Trusted Computing Base (TCB) means any solver bug could silently certify an invalid Wilo contract or unsafe lowering.

RFC-48 introduces **`src/verify/kernel.rs`**, a minimal, `std`-only, LCF-style proof kernel in Rust whose sole responsibility is checking explicit proof steps and minting values of an unforgeable `Theorem` type. By confining all logical soundness to a small, self-contained module (`< 1,500` LOC, zero `unsafe`, zero external crates), RFC-48 establishes the foundation for demoting external SMT solvers from trusted oracles to untrusted proof producers (RFC-49) and enabling solver-free proof-carrying compilation (RFC-50).

### Goals
- Keep the entire trusted logical kernel inside a single, human-auditable Rust module (`src/verify/kernel.rs`) strictly under **`1,500` LOC** with **`#![forbid(unsafe_code)]`** and zero external crate dependencies.
- Enforce **LCF-style unforgeability**: `Theorem` holds a private `FormulaId` and can only be constructed by the kernel's primitive inference rules.
- Support the exact logical fragment required by Wilo's VC generator (RFC-15, RFC-22, RFC-31):
  1. First-order logic with equality (propositional resolution, congruence closure, quantifier instantiation/Skolemization).
  2. Linear integer arithmetic (LIA) verified via rational/integer Farkas certificates.
  3. Fixed-width bitvectors (`BV32`, `BV64`) matching Wasm `i32`/`i64` two's-complement semantics.
  4. Inductive algebraic datatypes (constructor injectivity, disjointness, exhaustiveness, and structural induction).
- Explicitly tag any unproved assumption or user axiom via `Theorem::axiom(...)`, feeding directly into Wilo's `--audit-axioms` manifest (RFC-41).

### Non-Goals (Deferred to Future RFCs)
- Built-in proof search, SAT solving, or automated tactic synthesis inside the kernel (proof search remains in external solvers or user proof scripts).
- Higher-order logic, dependent type theory, or IEEE-754 floating-point transcendental axioms inside the core kernel (floating-point VCs remain axiomatized or reduced to bitvector encodings in RFC-22).
- Parsing Alethe solver logs (covered in RFC-49) or serializing `.wilo.proof` bundles (covered in RFC-50).

---

## 2. Logical Core & Unforgeable `Theorem` Architecture

### 2.1 Module Encapsulation (`src/verify/kernel.rs`)

The kernel exposes a `Kernel` arena owning hash-consed sorts, terms, and formulas. All constructors of `Theorem` are private to `src/verify/kernel.rs`:

```rust
#![forbid(unsafe_code)]

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SortId(u32);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TermId(u32);

/// An unforgeable, kernel-checked proposition bound to a specific `Kernel` instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theorem {
    kernel_id: u64,
    formula: TermId,
    /// Bitset / index list of explicit non-logical axioms this theorem depends on.
    axiom_deps: AxiomDeps,
}
```

Every inference rule verifies `thm.kernel_id == self.id` before combining premises, preventing cross-context forgery between distinct `Kernel` instances (which may register different datatype declarations).

### 2.2 Sorts and Hash-Consed Terms

The kernel's term language is a minimal many-sorted first-order logic with explicit sort checking on every `Kernel::mk_*` builder:

```rust
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Sort {
    Bool,
    Int,
    Bv(u8),                // 8, 32, or 64 (Wasm i8 storage, i32, i64)
    Adt(AdtDeclId),        // Closed inductive datatype registered in Kernel
    Array(SortId, SortId), // Functional select/store arrays (RFC-22)
    Uninterpreted(u32),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TermKind {
    Var(u32, SortId),              // Bound (de Bruijn) or free variable
    BoolLit(bool),
    IntLit(i128),
    BvLit(u64, u8),
    App(FuncSymId, Vec<TermId>),   // Uninterpreted / arithmetic / BV / ADT ops
    Eq(TermId, TermId),            // Polymorphic equality on identical sorts
    Not(TermId),
    Or(Vec<TermId>),               // Clauses for compact resolution
    And(Vec<TermId>),
    Implies(TermId, TermId),
    Ite(TermId, TermId, TermId),
    Forall(SortId, TermId),        // de Bruijn binder
}
```

Hash-consing guarantees `O(1)` syntactic equality (`TermId == TermId`) and ensures alpha-equivalent quantified formulas share identical IDs via de Bruijn indices.

---

## 3. Primitive Inference Rules

Every derived theorem must be justified by a finite sequence of primitive kernel rules. Each rule checks side conditions in polynomial (typically `O(1)`–`O(n)`) time without backtracking:

| Category | Rule | Premises / Witness | Conclusion |
| :--- | :--- | :--- | :--- |
| **Assumptions** | `Assume(phi)` | Local hypothesis `phi` in current scope | `phi \|- phi` |
| | `Axiom(id, phi)` | Registered RFC-41 axiom `id` | `\|- phi` (records `id` in `axiom_deps`) |
| **Propositional** | `TrueIntro` | — | `\|- true` |
| | `NotFalse` | — | `\|- (not false)` |
| | `Resolve(pivot)` | `C1 \/ pivot`, `C2 \/ ~pivot` | `C1 \/ C2` |
| | `Contradiction` | `phi`, `~phi` | `false` |
| | `ImpliesIntro` | Scope `phi \|- psi` | `\|- (=> phi psi)` |
| | `AndElim(i)` | `And(p0, ..., pn)` | `pi` |
| | `OrIntro(C)` | `p` where `p in C` | `Or(C)` |
| | `Tautology(em)` | Any `Bool` formula `phi` | `phi \/ ~phi` |
| **Equality** | `Refl(t)` | Any well-sorted `t` | `t = t` |
| | `Sym` | `s = t` | `t = s` |
| | `Trans` | `r = s`, `s = t` | `r = t` |
| | `Cong(f)` | `a_i = b_i` for `i = 0..k` | `f(a_0, ...) = f(b_0, ...)` |
| | `Subst` | `phi`, `s = t` | `phi[t / s]` (respecting binder capture) |
| **Quantifiers** | `ForallInst(t)` | `forall x: S. P(x)`, term `t: S` | `P[t / x]` |
| | `ForallIntro(c)` | `P(c)` for fresh Skolem constant `c` | `forall x: S. P(x)` |
| **LIA (Farkas)** | `FarkasLia(coeffs)` | Linear inequalities `L_i <= 0` with `c_i >= 0` | `false` iff `sum(c_i * L_i)` reduces to `k <= 0` with `k > 0` |
| | `IntTighten` | `a*x < b` (or integer divisibility cut) | `a*x <= b - 1` |
| **Bitvectors** | `BvConstEval(e)` | Ground `BV32`/`BV64` expression `e` | `e = eval(e)` |
| | `BvBitEq(w)` | Bitwise equivalence proof across `0..w` | `x = y` (two's-complement width `w`) |
| | `BvModArith` | Exact modular identity (e.g. `add`/`sub`/`and`/`or`/`shl`/`shr_u`) | Verified BV equality |
| **Arrays** | `SelectStoreSame` | `a`, `i`, `v` | `select(store(a, i, v), i) = v` |
| | `SelectStoreDiff` | `i != j` | `select(store(a, i, v), j) = select(a, j)` |
| **Datatypes** | `AdtInjective(C, k)` | `C(x_0, ...) = C(y_0, ...)` | `x_k = y_k` |
| | `AdtDisjoint(C1, C2)` | Distinct constructors `C1 != C2` | `C1(...) != C2(...)` |
| | `AdtAcyclic` | Constructor application containing `x` | `x != C(... x ...)` |
| | `AdtInduction(D, P)` | Base & inductive step theorems for all variants of `D` | `forall x: D. P(x)` |

### 3.1 Exact Rational/Integer Arithmetic for `FarkasLia`

Because `Cargo.toml` stays `std`-only, `FarkasLia` uses a small internal checked `BigInt` (`Vec<u64>` sign-magnitude, ~180 LOC inside `kernel.rs` or a private helper) to sum linear combinations `sum(c_i * L_i)` with zero risk of `i64`/`i128` overflow. A Farkas certificate fails immediately if any weight `c_i < 0`, any non-linear term remains uncancelled, or the resulting constant fails `k > 0`.

### 3.2 Structural Induction (`AdtInduction`)

For any closed inductive datatype `D` registered from Wilo's `deftype` (e.g., `List`, `Option`, `OrdNode`, `HashNode`), `AdtInduction` checks that for every variant `C_j(f_1, ..., f_m)` of `D`, the proof supplies a derived theorem proving `P(C_j(f_1, ..., f_m))` under the inductive hypotheses `P(f_r)` for every recursive field `f_r : D`. Only then does the kernel mint `forall x: D. P(x)`. This directly checks RFC-31 inductive lemma proofs without trusting the external solver's induction heuristic.

---

## 4. Proof-Object Checking & TCB Size Budget

A serializable `ProofScript` is a flat, topological DAG of `ProofStep` nodes referencing earlier step indices `StepId(u32)`:

```rust
pub struct ProofScript {
    pub decls: Vec<KernelDecl>,      // Sorts, ADTs, function symbols
    pub axioms: Vec<(AxiomId, TermId)>,
    pub steps: Vec<ProofStep>,       // Checked sequentially in O(steps.len())
    pub goal: TermId,                // Final step must conclude `goal` (or `false` under `~goal`)
}
```

Checking a `ProofScript` executes `Kernel::check_script(&mut self, script: &ProofScript) -> Result<Theorem, KernelError>` in a single forward pass:
1. Validate declarations (no duplicate ADT names, strictly positive recursive occurrences).
2. Replay each `ProofStep` in order, storing the resulting `Theorem` at `table[step_id]`.
3. Verify the final `Theorem`'s formula equals `script.goal` and has empty open local assumptions.
4. Return the checked `Theorem` along with its exact `AxiomDeps` set.

**TCB LOC Budget:**
- Term pool, sorts, substitution, and alpha-canonicalization: `~320` LOC
- Checked arbitrary-precision `BigInt` for `FarkasLia`: `~180` LOC
- Propositional, equality, quantifier, array, and ADT rules: `~450` LOC
- Bitvector ground/bitwise rules: `~250` LOC
- `ProofScript` sequential checker and error diagnostics: `~180` LOC
- **Total:** `~1,380` LOC (strictly below the `1,500` LOC ceiling).

---

## 5. Compiler Module Impacts

- **`src/verify/kernel.rs` (new):** Standalone, `#![forbid(unsafe_code)]`, `std`-only proof kernel containing `Kernel`, `Theorem`, `Sort`, `TermKind`, `ProofStep`, `ProofScript`, and `KernelError`.
- **`src/verify/mod.rs` (new/updated):** Re-exports `kernel` for RFC-49 (`alethe.rs`), RFC-50 (`cert.rs`), RFC-51 (`tv_lower.rs`), and RFC-52 (`tv_wat.rs`).
- **`Cargo.toml`:** Unchanged (zero external crate dependencies).

---

## 6. End-to-End Example

Consider a Wilo function with a simple arithmetic postcondition (RFC-12):

```clojure
(defn clamp-nonneg [^i64 x] -> i64
  (requires true)
  (ensures (>= result 0))
  (if (< x 0) 0 x))
```

The VC for `clamp-nonneg` negates the postcondition on both branches and seeks `false`:
- Branch 1 (`x < 0`, `result = 0`): negated goal is `result < 0` (`0 < 0`).
- Branch 2 (`not (x < 0)`, `result = x`): negated goal is `result < 0` (`x < 0`).

The corresponding `ProofScript` replayed by `src/verify/kernel.rs` checks both branches with zero solver trust:

```text
step 0: Assume      (and (< x 0) (= result 0) (< result 0))
step 1: AndElim(1)  [0]                      => (= result 0)
step 2: AndElim(2)  [0]                      => (< result 0)
step 3: Subst       [2, 1]                   => (< 0 0)
step 4: IntTighten  [3]                      => (<= 0 -1)
step 5: FarkasLia   [4] coeffs=[1]           => false       ;; 1 * (0 - (-1)) = 1 > 0
step 6: Assume      (and (not (< x 0)) (= result x) (< result 0))
step 7: AndElim(0)  [6]                      => (not (< x 0))
step 8: AndElim(1)  [6]                      => (= result x)
step 9: AndElim(2)  [6]                      => (< result 0)
step 10: Subst      [9, 8]                   => (< x 0)
step 11: Contradiction [10, 7]               => false
;; Final Theorem minted: |= (=> (or branch1 branch2) (>= result 0)), axioms={}
```

---

## 7. Verification Strategy

1. **Negative / soundness adversarial tests (`src/verify/kernel.rs` unit tests):**
   - Rejects negative or mismatched Farkas weights, non-linear products in `FarkasLia`, and integer-rounding cuts on non-integer terms.
   - Rejects `AdtInjective` across mismatched constructors, `AdtDisjoint` on identical constructors, and `AdtInduction` missing any variant or inductive hypothesis.
   - Rejects variable capture during `Subst` / `ForallInst`, mismatched sorts in `Eq`, open local `Assume` escaping a scope, and cross-`Kernel` `Theorem` reuse.
2. **Positive rule coverage tests:**
   - Unit tests exercising every primitive rule across `Bool`, `Int`, `Bv(32)`, `Bv(64)`, `Array`, and recursive `Adt` (`List`, `Option`).
3. **TCB audit & dependency gate (`tests/verify_kernel.rs`):**
   - Asserts `src/verify/kernel.rs` compiles with `#![forbid(unsafe_code)]`, has zero warnings under `cargo check` / `cargo test`, stays under `1,500` non-test LOC, and keeps `Cargo.toml` dependency-free.
