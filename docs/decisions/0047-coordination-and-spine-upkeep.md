# 0047 · The decider coordinates workers and keeps the spine, under nine quality points

Date: 9 Dec 2026 · Decided by: Jann · Surfaced by: P05 refinement (Jann's note from working with
BMad)

## Decision

Loom's own workers need a fast way to settle what lies between stories, and the architecture
spine needs small, frequent upkeep. Neither needs Jann. A new phase, **P21 · Coordination and
spine upkeep**, builds it:

- **Numbering** is Loom's service: decision numbers and story keys are handed out without clashes,
  and a clash that slips through is renumbered in the branch that merges second.
- **Coordination.** A worker asks about something between stories through `ask_decider`. The
  decider answers from the other story's approved design and plan, or asks that running worker.
  What they settle is a ruling. The decider sets the merge order of PRs that depend on each other.
- **Spine changes, tightening and widening,** are prepared and approved by the decider, judged by
  fresh read-only reviewer runs against nine ordered quality points (data in the planning repo,
  Jann edits them):
  1. fits the vision and the directives;
  2. no workaround;
  3. generalizable: future work can use it;
  4. one source of truth;
  5. uses what exists;
  6. enforceable by a test or a check;
  7. cheap to undo, or a higher bar;
  8. as small as it can be while general;
  9. traceable in plain words.

  A "no" on 1 or 2 rejects; any other "no" returns it for rework.
- **Never-cross lines** (vision, directives, an epic's scope and criteria, forbidden and protected
  paths, the gate, and anything Jann lists) always escalate to Jann.
- **Autonomy table** (`loom.toml`, these defaults; Loom reports how past decisions would have gone
  at other settings and never changes them itself):

  | Change | Needs |
  |---|---|
  | Tightening or completing | decider + 1 fresh reviewer |
  | Widening inside one component | decider + 1 fresh reviewer |
  | Widening across components | decider + 2 independent reviewers |
  | Hard to undo | decider + 2 independent reviewers |

- **Control after the fact.** Every spine change is a planning-repo PR that Loom merges, with a
  decision record (kind `ruling`) holding the points, the verdicts and the sources, and it enters
  Jann's review queue ranked by risk, where *flag* and *revert* work on it.

Jann: "I want the tool to keep quality high while still being as autonomous as possible", and on
hard-to-undo changes: "decider + 2 reviewers … is enough to catch a risky mistake".

## Options considered

- **Tightening only**: safer, but every widening waits for Jann; the nine points and the reviewers
  are the control instead.
- **Every hard-to-undo change escalates**: Jann judged two independent reviewers enough.
- **Fold it into P11**: too much for one phase; P11 stays the decider's core.
- **Interactive sessions too**: the trial's hand-run sessions are out of scope; this is for Loom's
  workers.

## Consequences

- Umbrella version 12: §1.1 (workers talking to each other through the decider is not a chat),
  §3.2 and T11 (the spine exception), §5.1, §5.3 (the decider's only write tools), §9 (P21, stage 2,
  21 phases for v1.0.0) and P21's entry.
- P21 depends on P07, P11, P12 and P15; Loom builds it itself in stage 2.
