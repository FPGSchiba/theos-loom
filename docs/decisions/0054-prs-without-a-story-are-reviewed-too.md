# 0054 · PRs without a story get the review loop too

Date: 22 Dec 2026 · Decided by: Jann · Surfaced by: P07 refinement (builder check)

## Decision

Branch protection requires `loom-review` on every PR, so PRs without a story need it too. Those are
Jann's own PRs, and those of his hand-run sessions.

- **Review:** they get fresh reviewer runs once CI is green, against the directives and the vision.
- **Findings:** listed on the PR, in the check's summary and a comment.
- **No judging and no fix runs:** nothing is judged, and no fix run pushes to the branch, so Loom
  never writes to Jann's branches.
- **The check:** `loom-review` is then posted as passed, "findings listed for Jann".
- **A new head with a changed patch** gets a new review.
- **No auto-merge:** Jann merges his own.

## Options considered

- **Posted as passed at once**, marked as Jann's: no independent review of his PRs.
- **`loom approve` required** before `loom-review` passes: an extra step for every PR of his.

## Consequences

- **Usage:** reviewer runs on Jann's PRs use his usage and count against the run limits.
- **P07 spec:** R-t.
