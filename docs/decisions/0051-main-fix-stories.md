# 0051 · A fix for the default branch is a bug story Loom pushes

Date: 22 Dec 2026 · Decided by: Jann · Surfaced by: P07 refinement (TU-07.6, R11)

## Decision

Two cases make Loom push a **bug story** to the component's `backlog/`:
- a check fails the same way on the default branch (TU-07.6);
- R11's decider is sure a fix beats a revert.

The story:
- **Front matter:** `origin: main-fix`, `loom: ready`.
- **Content:** the failing check, the default branch's SHA and the log excerpt, and one criterion:
  "`<check>` passes on the default branch".
- **How it runs:** through the normal loop and gate, as compliance stories do (decision 0035).
- **How it's pushed:** only as a new file, never over an existing one. It stays Loom's until Jann
  edits it.

R11's revert itself is mechanical (`git revert` by Loom's service) and skips the review loop.

## Options considered

- **A direct fix run without a story.** It's faster, but it makes a second kind of Loom PR the gate
  must know: R4 "no story", and a new R8 trailer form.

## Consequences

- **Umbrella:** §2.1 gains `origin: main-fix`; §3.2's push exception covers main-fix stories.
- **P07 spec:** R-l, R-m.
