# Loom integration layer and event bus — short architecture (draft 2 for P07)

Status: draft from the P07 refinement, 21 Dec 2026, revised after a fresh review. Jann asked for "a
general layer for each service we integrate, so we are not rebuilding things within the project",
and "an internal event bus we can input all GitHub events into, later extended with Claude
subscription events, finished runs and so on".

## 1. Problem

Each part of Loom talks to GitHub its own way: P05's `poll_pr` (`gh pr view`, one PR at a time),
P06's contract (App client, on demand). P07 needs more views (CI per PR, failing check logs, a red
default branch, every merge). Built the same way, each part polls, authenticates and handles rate
limits on its own, and nothing shares a notion of "something happened".

## 2. Shape

```text
 sources (one layer per service)        bus (PostgreSQL log + in-process doorbell)    readers
 ───────────────────────────────       ─────────────────────────────────────────    ───────
 github watcher (REST polls, ETags) ─┐                                              ┌ reconciler: woken, decides from snapshots
 runs (started, ended)              ─┤  append → events (ordered, idempotent) ──────┤ notifier (ntfy)
 claude (rate limit, auth failure)  ─┤  then signal tokio tasks                     ├ activity (P14), live stream (P13)
 state (P02 moves)                  ─┤                                              └ any later output channel
 loom CLI (loom approve, P16)       ─┘  (from another process: NOTIFY → same signal)
```

- **One integration layer per external service.** Every GitHub read and write goes through one
  crate, `loom-github`: the App client that sits in `loom-gate::github` today, P05's `gh` calls,
  and the watcher. It owns credentials (the App's installation token for reads and Loom's checks;
  Loom's service token, Jann's identity, for what must be his: auto-merge, labels, update-branch,
  revert PRs; T4, T4a), rate limits, retries and ETags. Others depend on its ports (traits), never
  on `reqwest` or `gh`. Claude usage and the notifier get the same treatment as they come.
- **Snapshots are the facts.** The layer keeps the latest view of what it watches: per PR (state,
  head SHA, labels, check runs with conclusion, app id, check suite and attempt), per default
  branch (head SHA, and the CI conclusion of every commit since the last one seen). P05's
  `story_prs.state` reads from it, so there is one owner of PR state.
- **The reconciler stays the only decider** (decision 0046). Every action that decides something
  is a reconciler step computed from snapshots and Loom's state: fix run, review loop, auto-merge,
  `needs-jann`, R11, review-queue entry (keyed by merge SHA, insert once). Events wake the
  reconciler; they never carry a decision.
- **The event log** is a PostgreSQL table `events` (seq, time, source, kind, subject: project,
  repo, PR, item, run; payload `jsonb`; idempotency key, unique). Kinds are a typed enum in
  `loom-core` with `serde`; tables in `loom-store`. Keys include what makes a change distinct,
  e.g. `github:checks:<repo>#<pr>:<head sha>:<suite id>:<attempt>:<conclusion>`, so a flaky
  rerun's second red is a new event.
- **Ordering.** Every append, from the server or the CLI, takes one constant PostgreSQL
  transaction-level advisory lock as its last statement before the insert (after any per-item
  `FOR UPDATE` lock, so the lock order is fixed), so commit order equals `seq` order and a reader
  of `seq > cursor` never skips a late commit. Rolled-back appends leave gaps in `seq`; cursors
  don't care. (`pg_snapshot_xmin` with `xid8` is the known alternative; for one user, the lock.)
- **Doorbell.** After the commit the bus signals tokio tasks in the process. The CLI's appends
  send `NOTIFY`; one listener in the server turns it into the same signal (P02's state sync
  already listens this way). A missed signal costs one timer tick, never an event.
- **Delivery is at least once.** Each output reader keeps a cursor (`event_cursors`). An effect
  that is a database row is written in the cursor's transaction (exactly once). An outside effect
  (an ntfy push) is recorded as an intent row keyed by the event first and sent after; a crash in
  between may send it twice, which is accepted.

## 3. The GitHub watcher

REST only (T5), with conditional requests: a `304 Not Modified` costs no primary rate limit.

- Per poll and watched repo (component repos, the planning repo): `GET /pulls?state=open`; for
  each head SHA that changed, `GET /commits/{sha}/check-runs` (has `app.id`) and
  `GET /commits/{sha}/status`.
- **Nothing that leaves the open list is lost:** a PR in the snapshot that is no longer open is
  read with `GET /pulls/{n}` (merged, or closed). A PR opened and merged while Loom was down is
  found through the default branch.
- **The default branch is read as history, not as a head:** `GET /compare/{last}...{head}` gives
  every commit since the last poll; each gets its check conclusions. So every merge is seen
  (TU-07.5) and a red commit followed by a green one is still seen as red (TU-07.4, R11 keyed by
  the commit's SHA). Pending is not concluded.
- **"CI green" means every required check that isn't Loom's own has concluded successfully.**
  Which checks are required is read from the branch rules (P06 reads them already).
  `loom-review`, `loom-contract` and `loom-approval` are excluded, else the review loop never
  starts.
- Events from the diff: `PrOpened`, `PrHeadMoved`, `ChecksConcluded { green | failed(checks) }`,
  `PrMerged { sha }`, `PrClosed`, `LabelsChanged`, `DefaultBranchCommit { sha, ci }`. `mergeable`
  is never diffed while it is `UNKNOWN`.
- Logs are fetched by the step that needs them (a fix run's brief): the Actions job of a check run,
  `GET /actions/jobs/{id}/logs`; a check that isn't an Actions job gives its run's `output` instead.
  The changed files of a merged PR for the risk score: `GET /pulls/{n}/files`.
- A rate-limit answer records `GithubRateLimited { resets_at }` and the watcher waits.
- **Webhooks:** Loom sits behind the VPN (T8) with no inbound route, so polling with ETags is the
  design, not a stopgap. A webhook source could later feed the same snapshots; nothing depends on
  it.

## 4. What it is not

- Not a job queue and not a second decider: nothing is taken by one reader, and no reader decides.
- Not the store of record for state or runs: P02's state events and P05's run events stay in their
  tables; their writers append a bus event (state moved, run started or ended) in the same
  transaction. Whether P13's live stream uses the bus `seq` as its event id (and typed run events
  join the bus) is P13's call; the envelope allows it.
- No external broker (NATS, Redis): one process, one user, PostgreSQL is already there.

## 5. What exists and why custom

- PostgreSQL and `sqlx` (in use), `tokio::sync` for the doorbell, `PgListener` for `NOTIFY` (P02).
- Durable queues on PostgreSQL (`pgmq`, `apalis`, `sqlxmq`) are competing-consumer job queues, and
  `pgmq` is an extension on the database VM; Loom needs a log every reader reads in full. The
  table, the locked append and the cursors are small; custom.
- `reqwest` for REST as the App client already does (decision 0043); `gh pr merge --auto --squash`
  for auto-merge (no REST endpoint for it).

## 6. Consequences

- **The App needs one more permission: Actions read** (job logs). Labels, auto-merge and
  update-branch use Loom's service token, so the App stays at Checks write plus reads (T4a: the
  App never commits or opens PRs). Jann changes it in the App's settings; the setup guide says so.
- **TU-07.6's rerun after a main fix** is `PUT /pulls/{n}/update-branch` (service token), since a
  rerun of the old merge commit wouldn't contain the fix.
- **Retention:** bus events pruned after 30 days like raw streams (T7), never above the lowest
  cursor.
- **Moves in P07:** P05's `poll_pr` and its `gh` calls move onto the layer (R-p already hands PR
  state to P07); `loom-gate::github` moves into `loom-github`. `RunLookup` (a database lookup) and
  the audit's `git ls-remote` (git, T5) stay.
- **T1 lists the crates.** A new crate `loom-github` is an umbrella edit (protected PR).
