# 0052 · The review queue's risk score is computed from data

Date: 22 Dec 2026 · Decided by: Jann · Surfaced by: P07 refinement (TU-07.5)

## Decision

`component.toml` gains `sensitive_paths` (globs), beside `forbidden_paths`. A merge's risk score is
computed in code from:
- lines changed;
- sensitive and protected paths touched;
- a review loop that ended as best effort with open findings;
- the number of fix rounds;
- whether it was a main-fix or a revert.

Each part that counts adds a plain-words reason, shown in the queue. The weights start as constants
in one module.

## Options considered

- **A model rates each merge.** It reads the directives' prose directly, but costs a run per merge,
  can drift, and is harder to check.

## Consequences

- **`loom-plan`:** the component format and its schema gain the field.
- **P07 spec:** R-n.
- **P15** shows the queue.
