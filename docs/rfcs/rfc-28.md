# RFC-28: Separate Multi-File Verification Summaries (`.wilo.vsum`) and Macro Span Fidelity

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-4 (`docs/rfcs/rfc-4.md`), RFC-19 (`docs/rfcs/rfc-19.md`), RFC-26 (`docs/rfcs/rfc-26.md`), RFC-27 (`docs/rfcs/rfc-27.md`)
- **Target:** Verified interface summary serialization (`src/verify/summary.rs`, `.wilo.vsum`, `--emit-summary` / `--use-summary`) and macro expansion-origin span chains (`src/macro_expand.rs`, `src/span.rs`)

---

## 1. Summary

Wilo compiles multi-file programs by passing library files ahead of application files on the command line (e.g., `wilo verify std/option.wilo std/vec.wilo std/ordmap.wilo std/hashmap.wilo app.wilo`). Two practical scaling and usability issues emerge as verified libraries grow:

1. **Redundant re-verification of upstream libraries:** Even with per-VC caching (RFC-26), parsing, macro-expanding, typechecking, lowering to `VerifyIR`, and generating VCs for every function body in `std/ordmap.wilo` and `std/hashmap.wilo` on every `app.wilo` check wastes time—and makes it hard to distribute pre-verified library interfaces.
2. **Macro-expanded diagnostic ambiguity:** Wilo's hygienic macro system (`src/macro_expand.rs`, RFC-4) currently replaces every expanded template node's span with the macro call-site span (or leaves template spans detached). When a verification condition fails inside a macro expansion—such as `(hashmap "a" 1 "b" (/ x 0))`, `(vec ...)`, or a user-defined `(defmacro checked-index ...)` contract macro—developers need to see **both** the user call site and the macro definition site where the failing check originated.

RFC-28 solves both problems:
1. **`src/verify/summary.rs` (`.wilo.vsum`):** Serializes verified library interfaces (record/ADT declarations, type invariants, `defspec` bodies, function signatures, `^pure`/`^total` effects, `requires`/`ensures` contracts, lemmas, and SHA-256 content digests) into compact, `std`-only S-expression `.wilo.vsum` files via `--emit-summary` and consumes them via `--use-summary`.
2. **Macro expansion-origin span chains (`src/span.rs`, `src/macro_expand.rs`):** Extends `Span` / diagnostic metadata with an optional `ExpSiteId` parent pointer table so every macro-introduced `SExpr` retains its full expansion chain (`call_site -> macro_def_site`), producing crystal-clear diagnostics for both compiler errors and verification failures.

### Goals
- Allow `std/option.wilo`, `std/vec.wilo`, `std/ordmap.wilo`, and `std/hashmap.wilo` to be verified once into `.wilo.vsum` files and reused across all downstream `wilo verify --use-summary` runs without re-verifying `std/` bodies.
- Keep `.wilo.vsum` format human-inspectable, deterministic, and parsed with zero external dependencies (reusing `src/sexpr.rs`!).
- Detect stale or tampered summaries automatically via cryptographic source/dependency digests (using RFC-26's `std`-only SHA-256).
- Preserve full macro expansion provenance (`call_site` + `def_site` + `macro_name`) through `macro_expand` → `parser` → `typecheck` → `VerifyIR` → `VcObligation` → counterexample diagnostics (RFC-24).

### Non-Goals
- Changing Wilo's compilation model (`wilo build` still compiles full `.wilo` sources to WasmGC because monomorphization needs function bodies; `.wilo.vsum` is strictly for modular verification).
- Cryptographic signing / PKI trust chains for third-party summaries.

---

## 2. Verification Summary Format (`.wilo.vsum`) (`src/verify/summary.rs`)

### 2.1 Contents of a Verified Summary

A `.wilo.vsum` file is a canonical S-expression document (parsed by `src/sexpr.rs`—zero dependencies!) containing only the **public verification interface** of verified input files, omitting all executable `defn` bodies:

```clojure
(wilo-vsum
  (version 1)
  (compiler-version "0.1.0")
  (solver "z3" "4.13.0")
  (source-digest "a3f9c1...")        ;; SHA-256 of verified source files
  (dep-digests                       ;; SHA-256 of any --use-summary inputs
    ("std/option.wilo.vsum" "7b2e04..."))
  (types
    (defrecord HashMap [k v]
      [^i64 len ^(HashNode k v) root]
      (invariant (>= len 0))))
  (specs
    (defspec hashmap-model-len [m] (get m len)))
  (contracts
    (defn-summary hashmap-get
      (effects ^pure ^total)
      (type-params [(k Hash) (v Any)])
      (params [m (HashMap k v)] [key k])
      (ret (Option v))
      (requires)
      (ensures [res] (==> (= (hashmap-len m) 0) (= res (None)))))
    (defn-summary hashmap-set
      (effects ^pure ^total)
      (type-params [(k Hash) (v Any)])
      (params [m (HashMap k v)] [key k] [val v])
      (ret (HashMap k v))
      (requires)
      (ensures [res] (>= (hashmap-len res) (hashmap-len m))))))
```

### 2.2 Soundness & Dependency Integrity

1. **Emission gate:** `--emit-summary <out.wilo.vsum>` writes the summary file **only** when every obligation in the verified files returns `Unsat` (never on `Sat`, `Unknown`, `Timeout`, or `--bmc` bounded-only runs!).
2. **Consumption (`--use-summary <file.wilo.vsum>`):**
   - Loads summarized records, ADTs, invariants, `defspec`s, and `defn` signatures/effects/contracts into the typechecker and `VerifyProgram` as **pre-verified external axioms**.
   - Downstream files can call summarized functions (getting full RFC-19 modular call verification: checking callee `requires` and assuming callee `ensures` + invariants) without needing the summarized `.wilo` bodies on the command line or re-running their VCs.
   - If a downstream file passes both `--use-summary std/hashmap.wilo.vsum` and `std/hashmap.wilo`, `wilo verify` checks `source-digest` against the file on disk: if it matches, `std/hashmap.wilo`'s VCs are skipped; if modified, `wilo verify` warns that the summary is stale and re-verifies `std/hashmap.wilo`.
   - If two summaries declare conflicting definitions for the same symbol name, `wilo verify` rejects with a clear summary-conflict error.

### 2.3 CLI Surface

```sh
# 1. Verify std/option.wilo and emit its verified summary
wilo verify std/option.wilo --emit-summary std/option.wilo.vsum

# 2. Verify std/hashmap.wilo against option's summary and emit hashmap's summary
wilo verify --use-summary std/option.wilo.vsum std/hashmap.wilo \
  --emit-summary std/hashmap.wilo.vsum

# 3. Verify app.wilo instantly using pre-verified std summaries
wilo verify --use-summary std/option.wilo.vsum \
  --use-summary std/hashmap.wilo.vsum app.wilo
```

---

## 3. Macro Expansion-Origin Span Chains (`src/span.rs`, `src/macro_expand.rs`)

### 3.1 Preserving Provenance Without Bloating `Span`

`Span` (`src/span.rs`) is `Copy` and embedded everywhere in the AST, `TypedExpr`, `VerifyIR`, and `VcObligation`. Keeping `Span` compact (`start: usize`, `end: usize`, `exp_id: u32`, where `0` means original user source) preserves `Copy` with negligible overhead:

```rust
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub exp_id: u32, // 0 = direct user source; > 0 = index into ExpansionTable
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpansionSite {
    pub macro_name: String,
    pub call_span: Span,     // where `(my-macro ...)` was invoked (may itself be expanded!)
    pub def_span: Span,      // template expression span inside `(defmacro my-macro ...)`
}

#[derive(Debug, Default, Clone)]
pub struct ExpansionTable {
    pub sites: Vec<ExpansionSite>, // 1-based indexing (exp_id - 1)
}
```

### 3.2 Tracking During `src/macro_expand.rs`

Whenever `Expander` instantiates a `MacroTmpl` for `(macro-name args...)`:
- **Template-introduced forms** (tokens written inside `defmacro`'s template body): allocate an `ExpansionSite { macro_name, call_span, def_span: tmpl_span }` and tag the emitted `SExpr` with `Span { start: call_span.start, end: call_span.end, exp_id }`.
- **User argument forms** (substituted pattern variables `MacroTmpl::Var`): preserve the user's original argument `Span` directly! So in `(hashmap "a" (/ x 0))`, the `DivByZero` obligation points directly to `(/ x 0)` in user code, whereas a check generated by a contract macro points to the macro call site *and* traces into the macro definition!
- Nested macro calls (`vec` expanding to `vec--from`, or `hashmap` expanding to `hashmap--from`) naturally form a linked chain via `call_span.exp_id` (bounded by `MAX_EXPANSION_DEPTH = 128`).

### 3.3 Diagnostic Rendering

When formatting any `CompileError` or `VerificationFailure` (RFC-24) whose `span.exp_id != 0`, `format_with_source` walks `ExpansionTable`:

```text
app.wilo:22:5: verify error [ArrayBounds]: array index may be out of bounds in `fetch`
  |
 22 |   (checked-get xs idx)
    |   ^^^^^^^^^^^^^^^^^^^^ in expansion of macro `checked-get`
  |
macros.wilo:6:12: note: failing expression originated from macro template here
  |
  6 |   `(array-get arr (- i 1)))
    |    ^^^^^^^^^^^^^^^^^^^^^^ index `(- i 1)` may be negative
  |
  = counterexample inputs:
      xs  = (array 10)
      idx = 0
```

---

## 4. Compiler Module Impacts

- `src/span.rs`: Adds `exp_id: u32` to `Span`, defines `ExpansionSite` and `ExpansionTable`, updates `CompileError::format_with_source` (and `src/lib.rs` multi-file span remapping) to render expansion chains cleanly.
- `src/macro_expand.rs`: Populates `ExpansionTable` while preserving argument spans and tagging template-introduced nodes; updates `expand` to return `(Vec<SExpr>, ExpansionTable)`.
- `src/verify/summary.rs`: Implements `VerifySummary`, `emit_summary`, `load_summary`, digest verification, and conflict checking.
- `src/main.rs`: Wires `--emit-summary <path>` and repeatable `--use-summary <path>` into `wilo verify`.

---

## 5. Verification Strategy

1. **Summary round-trip tests (`src/verify/summary.rs`):**
   - Serializes and reloads summaries covering records, recursive ADTs, type invariants, `defspec`s, polymorphic `Constraint`s (`Hash`, `Ord`, `Eq`, `Any`), `^pure`/`^total`, and `requires`/`ensures`; verifies deterministic byte-identical output.
2. **Summary soundness & staleness tests (`tests/verify_summary.rs`):**
   - Verifies `wilo verify --emit-summary` refuses to emit a `.wilo.vsum` file if any obligation fails, times out, or runs in `--bmc` mode.
   - Verifies downstream `app.wilo` verifies against `std/option.wilo.vsum` + `std/hashmap.wilo.vsum` without re-verifying `std/` bodies, and rejects violating a summarized `requires`.
   - Verifies modifying `std/option.wilo` triggers stale-summary detection via `source-digest` mismatch.
3. **Macro span fidelity tests (`tests/verify_macros.rs`):**
   - Verifies a `DivByZero` inside an argument to `(hashmap "k" (/ x 0))` points directly to `(/ x 0)` in the user file.
   - Verifies an `ArrayBounds` inside a macro template reports both the user call site and the macro definition site across separate files, including 2-level nested macros (`outer` → `inner`).
4. **Zero-regression check:** Confirms existing `wilo build`, `wilo expand`, and `tests/diagnostics.rs` pass with `exp_id = 0` for non-macro code.
