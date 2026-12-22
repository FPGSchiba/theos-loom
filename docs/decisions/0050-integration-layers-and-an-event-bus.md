# 0050 · One integration layer per service, and an event bus in PostgreSQL

Date: 22 Dec 2026 · Decided by: Jann · Surfaced by: P07 refinement ("important for me here is the
component that watches GitHub")

## Decision

- **One integration layer per external service, each its own crate**, so nothing is rebuilt
  inside the project. Every GitHub read and write goes through `loom-github`: the App client (moved
  from `loom-gate`), the service-token client (P05's `gh` calls) and the watcher. The push notifier
  is `loom-notify`. Later services (Claude usage, …) get the same. T1 lists the new crates.
- **An internal event bus**: a durable log in PostgreSQL (`events`), appended by every source
  (GitHub, runs, the Claude CLI, state moves, the `loom` CLI).
  - **Appends** are ordered (one advisory lock), idempotent (a unique key), and followed by an
    in-process signal. PostgreSQL `NOTIFY` only carries writes from another process.
  - **Readers** each keep a cursor. Delivery is at least once.
- **Snapshots are the facts; events only wake.** The watcher keeps the latest view of PRs, checks
  and the default branch's history. The reconciler stays the only part that decides (decision
  0046); no event carries a decision.
- **GitHub over REST with conditional requests** (T5), polling. Loom has no inbound route behind
  the VPN, so webhooks are not planned.
- **The App gets one more permission, Actions read**, for job logs. Labels, auto-merge,
  update-branch and revert PRs use Loom's service token, so the App still never commits or opens
  PRs (T4a). Jann sets the permission.

## Options considered

- **An in-memory bus only.** It is enough to wake the reconciler. But reactions that must happen
  once (a push for a red main, a review-queue entry per merge) and P13's resume by event id need the
  log. Inside one binary the signal is in memory anyway.
- **An external broker** (NATS JetStream, Redis Streams): the same job with one more service to run
  and secure, for one user's load.
- **Each part polling GitHub its own way**, as P05 and P06 do today: seven pollers, seven ways to
  handle tokens and rate limits.
- **The GitHub layer as a module of the `loom` binary**: no umbrella change, but `loom-gate` and
  `loom-store` couldn't use it. Jann: a separate crate is "the cleaner pattern".

## Consequences

- **Umbrella:** T1 lists the two crates.
- **P07** builds the bus, the watcher and both crates (P07 spec R-a to R-c).
- **Reviewed** by a fresh subagent during refinement. It led to three changes: REST instead of
  GraphQL (T5), merges read from the default branch's history so none is missed, and the reconciler
  stays the decider.
