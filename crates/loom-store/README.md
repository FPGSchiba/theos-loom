# loom-store

Loom's library for PostgreSQL through `sqlx`, with migrations by `sqlx migrate`.

It stores:

- the raw stdout and stderr of every run, as chunks (`run_stream_chunks`), kept for 30 days
  (`prune_raw_streams`, T7);
- the downloaded price list (`price_lists`, T14);
- the state of epics and stories: an append-only event log (`state_events`) and the current
  state of every item (`current_state`), both from `0002_state.sql`;
- component pauses: an append-only event log (`component_events`) and the current status
  (`component_state`), and the compliance stories Loom recorded (`compliance_stories`), from
  `0003_component.sql`.
- run records (P05, `runs`): `RunStore` stores a run's inputs (prompt, brief, repository, mount
  hashes), its events, its end with the verdict and stop cause, the decider calls of the run and the
  pull requests it opened (`prs`). Runs are facts (T6): an interrupted run is marked with
  `interrupted_at`, and its cause and verdict stay. The stages after the end (`captured_at`, the
  verdict, `closed_at`) are written one by one. One write replaces a cause and a verdict:
  `capture_failed` gives a completed run whose clone could not be captured the cause `Failed` and a
  verdict that names the capture, and closes it. From `0004_runs.sql` and
  `0007_run_interrupted.sql`;
- decider verdicts (`verdicts`, `0005`, `0006`): `VerdictStore` keeps the intake and slicing-review
  verdicts and the merge commits of Loom's own slicing PRs, which the reconciler reads;
- holds (`holds`, `0004`): `HoldStore` keeps what is held, since when and until when. Both `fail` and
  `hold` write a failure, and the later next try wins. A new hold starts at one try with either; on an open
  one `fail` counts a try and `hold` does not. `rest` makes an item wait without a failure. `tried` and `end`
  change a hold only while it is as the caller read it: the same row, without another failure. An ended hold
  stays as history. Holds and runs name no server: one database serves one.
- `SeenStore`: the content hash of each item the poller has seen (`seen`).

It implements the storage traits of `loom_core::run`: `PgRawStreamStore` (`RawStreamStore`) and
`PgPriceListStore` (`PriceListStore`). `loom-run` uses them only through those traits, and has
`loom-store` as a dev-dependency for its tests, never as a dependency.

## The state store

`StateStore` (made from a `PgPool`) keeps the state of epics and stories. The machines are in
`loom_core::state`; the store applies them.

`apply(&MoveRequest)` moves one item to one state, and it is one transaction:

- It checks the move with the state machine and writes the event, the updated `current_state`
  row and a `pg_notify('loom_state', project)`, which goes out when the transaction commits.
  On any error nothing is stored.
- The idempotency key is per project. The same key with the same move returns the stored event;
  with a different move it is `IdempotencyMismatch`.
- An item's identity (its component, and for a story its epic) is fixed by its first event.
- A story needs its epic: `UnknownEpic` when the epic has no state yet.
- When two first events of one item race, the loser gets `Conflict`.

Reads: `current`, `events`, `snapshot` (all items of a project). `rebuild` folds an item's events
into its status; `verify` checks, in one read-only transaction, that every item's current state
equals that fold (`Diverged` otherwise).

`StateStore::listener()` returns a `StateListener`. `recv` gives `Some(project)` for a move, and
`None` after the connection was lost and re-established (notifications meanwhile are gone, so
flush everything). It holds a connection of the pool: drop it before closing the pool.

Crash points (`state::CRASH_POINTS`) are fail points inside `apply`, behind the `failpoints`
feature. They are for tests only; the crash test of the `loom` crate uses them.

## The component store

`ComponentStore` (from a `PgPool`) mirrors the state store for a component's pauses
(`loom_core::component`). `change(&PauseRequest)` pauses or clears one cause in one transaction:
event, current status and `pg_notify('loom_state', project)`. The idempotency key is per project;
the same key and change returns the stored result, another change is `IdempotencyMismatch`.
`status` (`Active` when there are no events), `snapshot` and `verify(project)` (fold the events,
compare with the current rows, `Diverged` otherwise) read it.

The story records: `open_story` (`StoryOpen` when the component has an open story of that kind,
R-o), `open_stories`, `to_push`, `mark_pushed`, `close` (`Passed`, `Final`, `Dropped`), `to_drop`
(closed as passed, pushed, not yet dropped in git) and `mark_dropped`.

## Migrations

They live in `migrations/`, are applied by `loom_store::migrate`, and are never edited after they
merged. A phase adds the next file (`0001_run_runtime.sql`, `0002_state.sql`, `0003_component.sql`, then P05's `0004` to `0007`).

## Tests

Tests use a throwaway database made by `loom_store::testing::TestDb` (T4b);
`TestDb::create_with_pool_size` makes one with a pool of a given size. Start a throwaway
PostgreSQL and point the tests at it:

```sh
cargo xtask db up      # prints LOOM_TEST_DATABASE_URL=...; export it
cargo xtask db down    # removes it
```

Any throwaway PostgreSQL works through that variable. The gate's `test` and `coverage` parts
start one themselves when it is unset. Without a database the tests fail; they never skip.
`loom-run`'s and `loom`'s tests use the same variable and `TestDb`.
