# 0055 · An exact revert may remove the tests its commit added

Date: 22 Dec 2026 · Decided by: Jann · Surfaced by: P07 refinement (builder check)

## Decision

R6 passes a test deletion without Jann's approval when the PR's change is exactly the inverse of
one commit on the default branch. "Exactly" is checked in code: `git diff merge-base..head` must be
byte-equal to `git diff C..C^`. Every other part of R6 still applies.

So R11's revert never waits for Jann because of the tests it takes back.

## Options considered

- **Accept the wait.** The revert would wait for `loom approve` while the default branch stays red
  and the component stays paused.

## Consequences

- **`docs/repo-contract.md`:** R6 changes (protected PR).
- **`loom-gate`:** the contract input and the R6 rule.
- **P07 spec:** R-u.
