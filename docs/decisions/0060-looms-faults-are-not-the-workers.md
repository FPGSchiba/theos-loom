# 0060 · Loom's own faults never count against the work

Date: 27 Dec 2026 · Decided by: Jann · Surfaced by: P05's final review, rounds 1–3

## Decision

**Every fault in a run is recorded as Loom's or the worker's.** Only the worker's faults use a
retry or block an item.

- **Loom's faults** are everything outside the worker's doing: GitHub or the database unreachable,
  Podman or the worker image broken, a clone that fails, a mirror Loom dropped. They never use a
  retry and never block an item as failed.
- **Loom pauses and says why.** While a fault of its own lasts, Loom starts nothing that would hit it
  again, and the cause is visible, not only in the log. A fault of one component or one repository
  holds back only the items that need it.
- **Only the failed step is tried again,** never the paid work before it. A worker isn't run again
  because Loom couldn't judge, store or finish its run.
- **A finished run is kept until it has been judged and finished,** also across a restart of Loom.
- **What runs here is known, not guessed** from open records: a record nobody is working on is
  closed and doesn't hold a slot.

## Why

All three review rounds of P05 found new cases of the same mistake, and two fixes of one case caused
the next:
- **Round 1:** a run's end that could not be stored looked like a run still going. Its fix stored
  the end before the verdict, so a GitHub error in the verdict then read as the worker's failure.
- **Round 2:** that verdict error closed good pull requests and redid the work; a failed capture
  after a push blocked the story; block notes named no cause. The fix made an unjudged run an
  interrupted one.
- **Round 3:** an interrupted implementer is run again on its own finished branch and can fail for
  having nothing to do; a missing worker image blocks every ready story, one after another; one
  wrongly configured component takes the only slot for ever; a database outage at a run's end stops
  every start until a restart.

Engineering directive 3 applies: when fixes keep leaking, change the approach.

## Options considered

- **Put the approach into round 3's fixes** without a design. Faster, but it changes what a failed
  run is (P05 R-e) without a spec, and patches here caused new defects twice.
- **Patch only the cases found.** The next round would find more of the same.

## Consequences

- **P05:** its spec and plan get a short addendum, refined in its own session and approved by Jann,
  then built in a fresh implementation session on PR #50. The review loop then resumes with round 4.
- **The addendum replaces or confirms** these rulings: R-e (what a failed run is), R-y and C-6 (a
  failed capture is the run's failure), and round 2's: an unjudged run reads as interrupted, five
  interrupted runs in a row block the item, a finish that fails for an hour blocks its item.
- **For the addendum to settle:** whether an Anthropic outage longer than the CLI's own retries is
  Loom's fault too (today it counts as the worker's), and where Jann sees that Loom is paused before
  the UI exists.
- **Round 3's other findings** don't depend on this and are fixed in the round.
