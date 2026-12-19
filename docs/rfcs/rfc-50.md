# RFC-50: Proof-Carrying Compilation (`.wilo.proof` and Wasm Verification Custom Sections)

- **Status:** Draft
- **Date:** 2026-12-19
- **Depends on:** RFC-28 (`docs/rfcs/rfc-28.md`), RFC-41 (`docs/rfcs/rfc-41.md`), RFC-48 (`docs/rfcs/rfc-48.md`), RFC-49 (`docs/rfcs/rfc-49.md`)
- **Target:** Deterministic proof-carrying artifacts (`.wilo.proof` bundles + companion `.wat` custom-section metadata) via `src/verify/cert.rs`, enabling fast, solver-free verification (`wilo verify --verify-proof <path>`)

---

## 1. Summary

Re-running SMT solvers (`cvc5`/`z3`) in every CI job, release build, or downstream audit is slow, sensitive to solver version drift, and requires installing heavyweight external C++ binaries in every verification environment. Yet once RFC-48 (`kernel.rs`) and RFC-49 (`alethe.rs`) reconstruct a compact kernel `ProofScript` for every VC, *checking* that proof requires only Wilo's `std`-only `< 1,500` LOC kernel—running in milliseconds with zero solver dependencies.

RFC-50 introduces **Proof-Carrying Compilation** in **`src/verify/cert.rs`**:
1. **`wilo verify --emit-proof <path>`** (optionally alongside `wilo build`) writes a deterministic **`.wilo.proof`** certificate bundle containing cryptographic SHA-256 hashes of the source files, VC formulas, optional `.wat` output, every pruned kernel `ProofScript`, and the full RFC-41 axiom audit manifest.
2. **Companion `.wat` / Wasm Custom Section Metadata:** Emitted `.wat` modules can carry a structured proof-manifest reference block (and standard Wasm custom section `"wilo.proof.v1"` payload) binding the compiled WebAssembly artifact to its `.wilo.proof` bundle while remaining 100% valid for `wasmtime`.
3. **`wilo verify --verify-proof <path>`** independently validates all hashes, replays every `ProofScript` through `src/verify/kernel.rs`, enforces the RFC-41 axiom policy (`--audit-axioms`), and exits `0`—**with no `z3` or `cvc5` installed**.

### Goals
- Enable completely **solver-free, air-gapped verification** (`--verify-proof`) using only the `wilo` binary (`std`-only, zero external crates).
- Produce **byte-for-byte deterministic** `.wilo.proof` files given identical Wilo sources and reconstructed proofs (sorted entries, canonical S-expression encoding, no timestamps or host paths).
- Cryptographically bind the proof bundle to exact source inputs, generated VC formulas, and emitted `.wat` artifact via an internal `std`-only SHA-256 implementation (`~90` LOC).
- Preserve full compatibility with `wasmtime run -W gc=y,function-references=y,tail-call=y <file.wat>`.
- Surface every assumed axiom or trusted boundary prominently via `--audit-axioms` (RFC-41), failing if an unapproved axiom appears in a certificate.

### Non-Goals (Deferred to Future RFCs)
- Public-key cryptographic signing / PKI / Sigstore attestation (external tooling can sign the deterministic `.wilo.proof` file directly).
- Binary `.wasm` encoding inside Wilo itself (Wilo emits `.wat`; standard Wasm custom section metadata is emitted in WAT-compatible form and specified for `.wasm` assembly tools).
- Incremental distributed proof caching across network servers (local VC caching is covered in RFC-28).

---

## 2. `.wilo.proof` Canonical Bundle Format

A `.wilo.proof` file is a canonical, deterministic S-expression document (parsed by `src/sexpr.rs`) so it is human-inspectable, diff-friendly, and requires zero external serialization crates:

```lisp
(wilo-proof
  (version 1)
  (compiler "wilo-0.1.0")
  (inputs
    (source "std/option.wilo" (sha256 "9b4f..."))
    (source "app.wilo"        (sha256 "3c1a...")))
  (artifact
    (wat-sha256 "7e02...")
    (validated-lower true)
    (validated-wat   true))
  (axioms
    ;; RFC-41 audit manifest: empty list means zero unproved axioms
    (policy "zero-axioms")
    (entries))
  (vcs
    (vc
      (id "abs-diff::post::0")
      (span "app.wilo:3:12-3:49")
      (vc-sha256 "a19c...")
      (decls ...)
      (goal ...)
      (steps
        (0 assume ...)
        (1 and-elim (0) 1)
        ...
        (28 farkas-lia (4 11) (1 1))))
    ...))
```

### Integrity & Tamper-Resistance Guarantees
Every `.wilo.proof` verification (`--verify-proof`) checks **five bindings** in order:
1. **Source Binding:** Re-hashes each listed source file (when sources are supplied) and verifies every `(source path (sha256 ...))` digest matches.
2. **VC Regeneration Binding:** Re-runs Wilo's deterministic frontend (`lexer` -> `parser` -> `typecheck` -> VC generator) to compute expected VC digests (`vc-sha256`), verifying that **every** required VC in the program has a matching entry in `(vcs ...)`—preventing an attacker from silently deleting a failing VC from the bundle.
3. **Kernel Replay:** Replays every `(vc ...)`'s `(decls, goal, steps)` through a fresh `Kernel` instance (`src/verify/kernel.rs`), verifying the final `Theorem` matches `(goal ...)` with no open assumptions.
4. **Axiom Audit Binding:** Collects the union of `Theorem::axiom_deps` across all replayed VCs and verifies it exactly equals `(axioms (entries ...))`, then evaluates the active `--audit-axioms` policy (e.g., failing if any unexpected axiom is present).
5. **Artifact Binding (when `--wat <file.wat>` is provided):** Re-hashes the `.wat` file (excluding the trailing proof metadata comment block) against `(wat-sha256 ...)` and verifies the embedded proof-manifest digest matches the `.wilo.proof` file.

### Deterministic `std`-Only SHA-256
To honor Wilo's zero-dependency invariant (`Cargo.toml` stays `std`-only), `src/verify/cert.rs` includes a self-contained FIPS 180-4 SHA-256 implementation (`~90` LOC, `#![forbid(unsafe_code)]`) verified against NIST test vectors in unit tests.

---

## 3. Wasm Verification Custom Section & `.wat` Embedding

WebAssembly's binary specification supports ignored `(custom ...)` sections (`section id = 0`), while standard WAT syntax (`wasmtime`'s `wat` parser) accepts `@custom` annotations (or structured comments when targeting strict WAT 1.0 parsers). Wilo supports two clean modes:

1. **WAT Metadata Footer (always valid in `wasmtime`):**
   ```wat
   ;; @wilo-proof-v1
   ;;   bundle-sha256: 4f8e1c...
   ;;   vcs-checked: 14
   ;;   axioms: 0
   ;;   tv-lower: true
   ;;   tv-wat: true
   ```
   Emitted at the end of `.wat` by `src/emit_wat/mod.rs` when `--emit-proof` is active. Because it uses standard WAT line comments, `wasmtime run -W gc=y,function-references=y,tail-call=y` executes the file with zero runtime or validation overhead.
2. **Wasm Custom Section `"wilo.proof.v1"` (`--emit-wasm-custom-section`):**
   Emits a WAT `@custom "wilo.proof.v1" (after last) "..."` annotation carrying a compact TLV payload so `.wasm` binaries assembled via `wasm-tools parse` carry the verification binding natively inside the binary custom section:

   | Field | Bytes | Encoding |
   | :--- | :---: | :--- |
   | `magic` | `4` | ASCII `"WLPR"` |
   | `version` | `2` | Little-endian `u16` (`1`) |
   | `flags` | `2` | Bit 0: `validated-lower`, Bit 1: `validated-wat`, Bit 2: `zero-axioms` |
   | `vc_count` | `4` | Little-endian `u32` number of checked VCs |
   | `axiom_count` | `4` | Little-endian `u32` number of RFC-41 axiom entries |
   | `bundle_sha256` | `32` | SHA-256 of the companion `.wilo.proof` bundle |

   Total fixed payload size is `48` bytes—negligible in production `.wasm` binaries while cryptographically binding the binary to the complete offline proof bundle.

---

## 4. CLI Workflow & Compiler Module Impacts

### CLI Flags (`src/main.rs`)
- `wilo verify --kernel-check --emit-proof build/app.wilo.proof app.wilo`
  - Runs SMT solving + Alethe kernel reconstruction (RFC-49) and emits `build/app.wilo.proof`.
  - Can be combined with `--validate-lower` (RFC-51) and `--validate-wat` (RFC-52) to include translation-validation proofs in the same bundle.
- `wilo verify --verify-proof build/app.wilo.proof app.wilo`
  - Runs **entirely offline without any SMT solver**, checking source hashes, VC completeness, kernel replay, and axiom manifest.
- `wilo verify --verify-proof build/app.wilo.proof --audit-axioms app.wilo`
  - Prints the full RFC-41 axiom ledger and exits non-zero if any unapproved axiom is referenced.

### Compiler Module Impacts
- **`src/verify/cert.rs` (new):** SHA-256, canonical S-expression `.wilo.proof` encoder/decoder, VC-completeness checker, kernel batch replayer, and `.wat` custom-section / footer reader-writer.
- **`src/emit_wat/mod.rs`:** Optional emission of the `;; @wilo-proof-v1` footer or `@custom "wilo.proof.v1"` annotation when proof metadata is attached.
- **`src/main.rs`:** Wires `--emit-proof <path>`, `--verify-proof <path>`, and `--audit-axioms`.

---

## 5. End-to-End Example

```sh
# Developer machine (has cvc5 installed):
wilo verify --kernel-check --emit-proof dist/ledger.wilo.proof std/option.wilo ledger.wilo
# => [OK] ledger.wilo: 18 VCs kernel-checked, wrote dist/ledger.wilo.proof (14.2 KiB, 0 axioms)

# Air-gapped CI / deployment gate (NO z3, NO cvc5 on PATH):
PATH=/usr/bin:/bin wilo verify --verify-proof dist/ledger.wilo.proof --audit-axioms std/option.wilo ledger.wilo
# => [VERIFIED] dist/ledger.wilo.proof
#    sources: 2 matched (sha256 OK)
#    vcs:     18/18 complete and kernel-checked (3.4 ms)
#    axioms:  0 (policy: zero-axioms PASS)
```

If someone edits a single character in `ledger.wilo` or deletes one `(vc ...)` block from `dist/ledger.wilo.proof`, `--verify-proof` immediately fails:

```text
error: proof certificate verification failed
  -> source digest mismatch for ledger.wilo (expected 3c1a..., found 88d0...)
  -> missing VC certificate for `transfer::post::1`
```

---

## 6. Verification Strategy

1. **SHA-256 & canonical serialization tests (`src/verify/cert.rs`):**
   - NIST FIPS 180-4 test vectors (empty string, `"abc"`, multi-block 448-bit boundary).
   - Determinism test: emitting `.wilo.proof` twice from identical inputs yields byte-for-byte identical files.
2. **Tamper & completeness tests (`tests/verify_cert.rs`):**
   - Corrupting (a) a source byte, (b) a single proof step, (c) a `vc-sha256` hash, (d) deleting a VC entry, (e) concealing an axiom in `(axioms ...)` while using it in a step, and (f) modifying emitted `.wat` instructions—all fail `--verify-proof` with specific diagnostics.
3. **Solver-free CI test (`tests/verify_cert.rs`):**
   - Spawns `wilo verify --verify-proof` with an empty `PATH` (ensuring neither `z3` nor `cvc5` can be executed) and verifies exit code `0`.
4. **Runtime compatibility test:**
   - Runs emitted `.wat` (with `;; @wilo-proof-v1` footer) under `wasmtime run -W gc=y,function-references=y,tail-call=y` and verifies identical stdout and exit code.
