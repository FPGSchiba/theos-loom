# 0045 · Loom runs ready backlog stories, without an epic

Date: 3 Dec 2026 · Decided by: Jann · Surfaced by: P05 refinement

## Decision

A `ready` story in a component's `backlog/` belongs to no epic. P05's loop runs it: it gets a
story intake through the decider's interface, then the same refiner → implementer loop as any
story. The store and the `_state/` mirror carry stories without an epic.

## Options considered

- **Epic-only stories in P05, backlog stories later**: compliance stories (P06, decision 0035) live
  in `backlog/`, so a drift-paused component could not clear its pause through a worker until that
  later phase.

## Consequences

- P02's store accepts a story move with no epic; the mirror writes such stories per component.
- P11's intake covers backlog stories through the same interface as epics.
