# 0044 · Two private sandbox repos on GitHub for live end-to-end tests

Date: 3 Dec 2026 · Decided by: Jann · Surfaced by: P05 refinement

## Decision

Loom's live end-to-end tests run against two private sandbox repos on GitHub: a planning repo and
a component repo. P05 creates them (with Jann's OK at that step) and its live test uses them;
later phases (P07's auto-merge and checks, and every end-to-end test after) reuse them. The tests
restore the repos to fixtures kept in theos-loom, with new commits, never a force push.

## Options considered

- **Local bare remotes with a stub `gh`**, like P04's live test: nothing on GitHub, but "becomes a
  PR" and the slicing merge are only ever simulated, and no later phase can reuse the setup.

## Consequences

- The live tests need a GitHub token scoped to the two sandbox repos, besides the Claude login.
- CI keeps proving everything without a model and without GitHub, against local copies of the same
  fixtures.
