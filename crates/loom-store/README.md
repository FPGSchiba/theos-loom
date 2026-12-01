# loom-store

Loom's library for PostgreSQL through `sqlx`, with migrations by `sqlx migrate`.

It stores:

- the raw stdout and stderr of every run, as chunks (`run_stream_chunks`), kept for 30 days
  (`prune_raw_streams`, T7);
- the downloaded price list (`price_lists`, T14);
- the state of epics and stories: an append-only event log (`state_events`) and the current
  state of every item (`current_state`), both from `0002_state.sql`.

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

## Migrations

They live in `migrations/`, are applied by `loom_store::migrate`, and are never edited after they
merged. A phase adds the next file (`0001_run_runtime.sql`, `0002_state.sql`).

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
