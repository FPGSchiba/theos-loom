# 0030 · The fork is a standalone repo, and every change to it waits for Jann

Date: 29 Nov 2026 · Decided by: Jann · Surfaced by: P04 refinement

## Decision

- `FPGSchiba/bmad-method` is a standalone public repo, not a GitHub fork. It carries upstream's
  history up to `v7.0.0` (the latest stable release when it was cut; v6.12.x has no PO and no
  ticket tree, which decision 0020 needs), with upstream as a second git remote.
- Its `main` is protected. Every PR to it waits for Jann's merge and never gets auto-merge: the
  kit is what every worker obeys. Jann: "That is a fine cost."

## Options considered

- **A GitHub fork:** a "Sync fork" button, but PRs default to targeting bmad-code-org, so one
  wrong command would publish kit changes upstream, and one-click syncing invites the automatic
  pulls that umbrella §4 rules out.
- **Fork PRs merging on green:** faster kit changes, but a worker's instructions could change
  without Jann seeing them.

## Consequences

Each kit version is one Jann has seen. P04's own fork PR waits for him too.
