# 0030 · Events are the truth; crash points prove restarts; the mirror is regenerated

Date: 29 Nov 2026 · Decided by: Jann · Surfaced by: P02 refinement

## Decision

- **Store:** an append-only `state_events` table is the truth. Each move also updates a
  `current_state` table in the same transaction, for fast reads and to hold where a blocked item
  came from. Every move carries an idempotency key, so a step repeated after a crash is not
  applied twice. Rebuilding from the events must equal `current_state`.
- **Crash test:** named crash points (the `fail` crate, test builds only) at every lasting step;
  a child process is aborted at each point in turn, restarted, and must end like a run that was
  never killed.
- **Mirror:** every flush regenerates `_state/` from the database on top of the latest
  `origin/main`, stages only `_state/`, checks nothing else is staged, commits and pushes; a
  rejected push fetches and redoes the flush. Never a merge, rebase or force push.

## Options considered

- Store: events only, folded on every read; or a state table plus an audit log.
- Crash test: killing a child at random moments over many rounds.
- Mirror: rebasing Loom's commit onto Jann's.

## Consequences

- A few test-only crash-point macros sit in the store and the sync code.
- Jann's files can't be touched by a mirror commit, by construction and by a check in code.
