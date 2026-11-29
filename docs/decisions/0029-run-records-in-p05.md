# 0029 · Run records and run events go to PostgreSQL in P05

Date: 29 Nov 2026 · Decided by: Jann · Surfaced by: P02 refinement

## Decision

P02 stores the epic and story transitions only. The tables for run records and P03's typed run
events come with P05, the first phase that drives runs and can prove them end to end. A
transition's cause carries an optional run id, so a move can already name the run behind it.

## Options considered

- **P02 adds `runs` and `run_events` now**: the whole store designed in one place, but tested
  only in isolation until P05.

## Consequences

- P03's spec sentence "P02 stores run events" points one phase too early; P02's spec says so,
  P03's isn't edited.
- P13's stream of run events waits for P05's tables.
