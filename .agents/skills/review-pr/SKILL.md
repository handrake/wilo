---
name: review-pr
description: >-
  Reviews a Wilo GitHub pull request and posts the result as a structured GitHub
  review (one summary comment plus severity-tagged inline comments). Use this
  skill whenever asked to review a PR (e.g. "PR 55 검토", "review #42"), or to
  post/upload a code review to GitHub.
---

# Review a Wilo Pull Request

Produce a low-noise, actionable review and post it with the GitHub Reviews API.

> **Always post.** Every run of this skill ends by posting the review to GitHub
> (steps 4–6). Do not stop after the chat report to ask whether to post.

The format follows common LLM code-review practice: **one summary comment +
line-anchored inline comments**, each tagged with a fixed severity.

## Severity Scale

| Tag | Meaning | Typical examples |
| :-- | :-- | :-- |
| `🚨 Blocker` | Must fix before merge | Miscompilation, invalid WAT, broken invariant from `AGENTS.md`, new crate dependency, failing tests |
| `⚠️ Should fix` | Fix in this PR unless justified | Logic bug in an edge case, missing tests for new behavior, RFC/merge-order problem |
| `💡 Suggestion` | Optional improvement | Maintainability, wording of claims, CI robustness |
| `🧹 Nit` | Trivial | Comment typos, naming |

Do **not** comment on anything `cargo fmt` / `clippy` already enforce. Drop nits
if there are more than ~5 of them.

## Procedure

1. **Collect context** (read-only; no worktree needed):
   ```sh
   gh pr view <N> --json title,body,author,baseRefName,headRefOid,files,commits
   gh pr diff <N>
   gh pr checks <N>
   ```
   If you need full files, `git fetch origin pull/<N>/head:pr<N>-review` and use
   `git show pr<N>-review:<path>`; delete the branch afterwards.

2. **Review in passes**, so each one gets full attention:
   1. **Correctness / behavior preservation** — for every refactor of
      production code, argue (or prove) that it is equivalent to the old code.
   2. **Architectural invariants** from `AGENTS.md` — std-only `Cargo.toml`,
      lexer → parser → typecheck → lower → emit_wat pipeline, WasmGC-only heap,
      monomorphization, unit elision, closure subtyping rules, `return_call` in
      tail position.
   3. **Tests & verification** — new behavior covered in `tests/`, CI green,
      claims in the PR body match what the code/tests actually prove.
   4. **Process** — Conventional Commit subjects, `Co-Authored-By` trailer,
      related RFC exists/merged and its status is correct (see `sync-rfc-status`).
   5. **Docs/comments** — comments agree with the code they describe.

3. **Draft the findings**: verdict, behavior-preservation findings, numbered
   issues with severity. Then continue straight to posting — no confirmation.

4. **Write the review spec** as JSON in the conversation scratch directory
   (not in the repo):
   ```json
   {
     "verdict": "✅ LGTM with minor comments",
     "summary": "Markdown body: behavior-preservation table, findings table, etc.",
     "comments": [
       {
         "path": "src/span.rs",
         "line": 241,
         "severity": "suggestion",
         "title": "3-byte comment doesn't match the constrained range",
         "body": "Explanation.\n\n```suggestion\n            // fixed line\n```"
       }
     ]
   }
   ```
   - `severity` ∈ `blocker`, `should-fix`, `suggestion`, `nit`.
   - `line` is the line number in the **new** file (right side of the diff) and
     must fall inside a diff hunk. Use `git show pr<N>-review:<path> | grep -n`.
   - Inline body: *what is wrong → why it matters → fix*. Prefer GitHub
     ```` ```suggestion ```` blocks when the fix is a drop-in line replacement.

5. **Validate, then post** with the helper script from the repo root:
   ```sh
   .agents/skills/review-pr/scripts/post_review.py <N> review.json --dry-run
   .agents/skills/review-pr/scripts/post_review.py <N> review.json
   ```
   The script:
   - pins the review to the PR's current `headRefOid`,
   - rejects inline comments whose `line` is not on the right side of a hunk,
   - picks the review event: `COMMENT` when the PR author is the
     authenticated user (GitHub forbids approving your own PR), otherwise
     `REQUEST_CHANGES` if any `blocker` exists, else `COMMENT`
     (pass `--approve` to submit `APPROVE` when there are no blockers),
   - appends an AI-generated disclosure footer to the summary.

6. **Reply** in chat with the findings from step 3 and the review URL printed
   by the script. State explicitly if
   proofs/tests were not re-run locally.
