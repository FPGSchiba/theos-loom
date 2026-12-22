# 0057 · Faster checks: P23, in stage 2

Date: 22 Dec 2026 · Decided by: Jann · Surfaced by: P07 refinement (after the research for P22)

## Decision

A stage-2 phase, **P23 · Faster checks**, which Loom builds itself after P22.

**Goal:** every check as fast as it can be without changing its verdict.
- **Targets:** Loom's own full local gate in at most 5 minutes in a warm worker, and CI's
  confirmation in at most 4 minutes.
- **Same verdict:** a set of fixture commits gets the same verdict before and after every speed-up.
- **Inner loop:** a worker may run only the tests its change affects while working. The run before
  a push is always the full gate.
- **Tracking:** check durations are tracked per merge, and a check whose median grows past its
  budget is flagged with the merge that slowed it.

Candidate techniques, from the research, for P23's own refinement:
- one instrumented run for both the test and the coverage verdicts;
- one integration-test binary per crate;
- splitting the slowest tests;
- test databases cloned from a template;
- `line-tables-only` debug info;
- building `xtask` once in CI.

## Options considered

- **All of it inside P22**: P22 would grow, and its first goal (CI is not the loop) matters more
  than the minutes.

## Consequences

- **Umbrella:** §9 gets the phase and its entry; Loom v1.0.0 is all 23 phases.
- **Evidence:** `docs/research/fast-checks.md`.
