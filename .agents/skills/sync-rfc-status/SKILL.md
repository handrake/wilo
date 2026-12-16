---
name: sync-rfc-status
description: >-
  Audits and updates Wilo RFC status headers (`Draft`, `Implemented`, `Superseded`)
  in `docs/rfcs/rfc-*.md` and keeps `README.md`'s RFCs & Roadmap section in sync.
  Use this skill whenever an RFC implementation is completed, before opening or
  merging an RFC pull request, or when asked to update or audit RFC statuses.
---

# Sync Wilo RFC Statuses

Keep every RFC document's `- **Status:**` header accurate with respect to the
compiler implementation and synchronized with `README.md`.

## Allowed Status Values

- `Draft` — Design proposal not yet fully implemented in the compiler.
- `Implemented` — Implemented in `src/` and verified by passing `cargo test` (including `wasmtime` execution tests).
- `Superseded` — Replaced by a newer RFC (link the superseding RFC in the header).

## Procedure

1. **Audit current RFC statuses and README entries:**
   Run the helper script from the repository root:
   ```sh
   .agents/skills/sync-rfc-status/scripts/check_rfcs.sh
   ```
   It prints every `docs/rfcs/rfc-*.md` file with its current `Status:` line and
   shows matching lines from `README.md`.

2. **Verify implementation state for any `Draft` RFC:**
   - Check `src/`, `examples/`, and `tests/compiler_tests.rs` to confirm whether
     the RFC's goals are implemented.
   - Run `cargo test` to verify all tests for that RFC pass with zero warnings.

3. **Update RFC headers:**
   - For each completed RFC, update line 3 of `docs/rfcs/rfc-N.md`:
     ```markdown
     - **Status:** Implemented
     ```
   - Never change an RFC to `Implemented` if core goals from its `## 1. Summary`
     are still unimplemented or tests are failing.

4. **Sync `README.md` (`## RFCs & Roadmap`):**
   - Ensure every RFC in `docs/rfcs/` is listed with a relative link and the same
     status (`Implemented`, `Draft`, or `Superseded`) as its header.

5. **Validate:**
   - Re-run `.agents/skills/sync-rfc-status/scripts/check_rfcs.sh` and confirm
     zero mismatches between `docs/rfcs/rfc-*.md` and `README.md`.
   - When committing, follow `AGENTS.md` (Conventional Commits such as
     `docs(rfcs): mark RFC-N as implemented` plus the `Co-Authored-By` trailer).
