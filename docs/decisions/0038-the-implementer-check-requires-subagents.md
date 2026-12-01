# 0038 · The implementer check requires a task implementer and a task review

Date: 1 Dec 2026 · Decided by: Jann · Surfaced by: P04's live test (decision 0027)

## Decision

`loom kit check --role implementer`, and with it the implementer's stop hook, fails while the
dispatch log (`.git/loom/dispatches.jsonl`, R-u) holds no allowed start of the task-implementer
template and no allowed start of the task-reviewer or re-review template: "no subagent built a
task" and "no per-task review". Until both are there, the run cannot end on its own (the stop
hook blocks it, up to its three blocks), and P05's verdict fails.

## Why

The first live run of P04's implementer case (1 Dec 2026, Sonnet) built both plan tasks with four
`Bash` calls and said so: "I did both plan tasks myself instead of dispatching a subagent per task,
since they were small." The overlay told it to use subagent-driven-development; nothing in code
held it to that, because the check only reported the counts. Directive 6: a rule that matters is a
check, not a prompt.

## Options considered

- **One implementer and one review per plan task**: counts the plan's `### Task N` headings, which
  ties the check to superpowers' plan format. Not now.
- **Allow inline work for small tasks**: the live test would stop asserting per-task reviews;
  nothing would show that a review ran.
- **Stronger overlay text only**: a prompt, not a check (directive 6).

## Consequences

- A small story pays for at least one task subagent and one task reviewer.
- The live test's implementer case stays as written: it asserts per-task reviews in the log.
- P04's spec changes R-l and R-u and its TU-04.6 test row; the code follows in its own PR.
