# 0027 · The epic and story transitions; blocked remembers where it was

Date: 29 Nov 2026 · Decided by: Jann · Surfaced by: P02 refinement

## Decision

A `blocked` epic or story remembers the state it was blocked in. Unblocking returns it there, so
the board keeps its column and a resumed refinement goes on where it stopped. A story can also
restart from `queued` (a clean branch) from any state but `merged`, which also serves the later
re-run command. A ready epic that Jann changes goes back to `intake`, from `active`, `blocked` or
`done`. `merged` is final; a revert is a new follow-up story. There are no backward steps inside
the flow: review fixes keep a story in `in-review`, a design the decider returns keeps it in
`refining`, and a retry is a new run, not a move. Whether a move is legal depends on the states
only; the actor is recorded, not checked.

The full tables are in `docs/specs/phases/P02-store-and-state-machines.md` §5.2.

## Options considered

- **Unblocking always restarts** (story to `queued`, epic to `intake`): simpler, but finished
  refinement is redone and the card jumps columns.

## Consequences

- The state type of a blocked item carries the state it left; the mirror files show only
  `blocked`.
- Adding a move later is one line in the rules and one row in their tests.
