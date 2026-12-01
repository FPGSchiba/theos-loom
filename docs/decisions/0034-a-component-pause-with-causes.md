# 0034 · A component pause carries its causes; a drift pause clears itself

Date: 1 Dec 2026 · Decided by: Jann · Surfaced by: P06 refinement

## Decision

A component has a state of its own: active, or paused with one or more causes (drift, Jann, a red
main branch). Every change is an event in PostgreSQL with its time, cause and actor, mirrored to
`_state/<component>/component.toml`. A component runs only when no cause is left. A drift pause
clears itself when an audit passes again: after a merge to the paused component, and at the
nightly audit. While a component is paused only for drift, its compliance stories may run, and
nothing else.

## Options considered

- **Jann resumes every drift pause by hand**: stricter, but every drift costs him a click after he
  has already merged the fix, which is the human step anyway.
- **One pause flag without causes**: a drift that clears would also lift Jann's own pause.

## Consequences

- P05 and P08 ask `may_start` before starting a run.
- P07 pauses for a red main branch (R11) with its own cause; P16 adds Jann's pause and resume.
