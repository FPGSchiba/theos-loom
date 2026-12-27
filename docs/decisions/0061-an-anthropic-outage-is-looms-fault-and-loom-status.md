# 0061 · An Anthropic outage is Loom's fault; `loom status` shows what is paused

Date: 27 Dec 2026 · Decided by: Jann · Surfaced by: the refine step of P05's second addendum
(decision 0060)

## Decision

- **An Anthropic outage is Loom's fault too.** When the API still fails after the CLI's own retries,
  the run uses no retry. Loom pauses new runs, tries again with growing gaps, and the next run goes
  on from the interrupted one's work. Only an API error the CLI itself reports counts; any other
  crash of the CLI stays the worker's.
- **`loom status` is where Jann sees that Loom is paused,** until the UI exists. There is no status
  file in the planning repo. Jann: "I think the UI will come fast enough where we do not have to
  worry about a seperate status file."
- **Every stage of a run is recorded and tried again on its own:** worker, capture, verdict, finish.
- **P05's tables change in place.** Loom is not in use, so no stored data is converted.

## Options considered

- **An outage counts as the worker's failure**, as before: simpler, but two failures in one outage
  block a story, and nothing can unblock one before later phases.
- **`_state/loom.toml` in the planning repo** next to `loom status`, readable on GitHub; also with a
  push notification now. Not needed for the short time until the UI.
- **The driver retries inside the run's own task.** A smaller change, but a restart still loses
  finished runs, which decision 0060 rules out, and the slot stays taken meanwhile.

## Consequences

- P05's spec gets §11, its plan Part D, built on PR #50.
- Notifications and the health page stay in P19.
