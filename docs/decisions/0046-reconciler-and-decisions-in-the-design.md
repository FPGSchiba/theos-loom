# 0046 · A reconciler drives the loop; every design lists its decisions

Date: 3 Dec 2026 · Decided by: Jann · Surfaced by: P05 refinement

## Decision

- **A reconciler.** On every poll, and whenever a run ends or the decider replies, Loom computes
  the next step of every epic and story from git and PostgreSQL and executes it. The rules are one
  pure function, a Rust `match` per state (Jann: "with Rust matches the code should be pretty
  readable"). P08 adds its scheduling policy as a filter over the possible steps; there is no job
  queue.
- **Decisions during refinement.** Every design has a section *Decisions during refinement* with
  one entry per question the decider answered: the question, the answer, and what the design does
  because of it. `loom kit check` fails a design with fewer entries than answered questions. With
  P05's test stand-in, the entries are TU-05.3's assumptions; with P11, they are the decider's
  decisions, traceable in the story's own files.

## Options considered

- **One task per story walking the steps in order**: easiest to read, but its progress lives in
  memory and a crash needs a separate recovery path (T6).
- **A job queue in PostgreSQL**: durable, but the state lives twice (story states and queue rows)
  and P08 would bend around a second scheduling idea.
- **Only the test stand-in's assumptions in the design**: a rule that exists only for tests.

## Consequences

- P08's scheduler filters and orders the reconciler's steps.
- The kit's refiner rules ask for the section (kit 1.1.0, a fork PR).
