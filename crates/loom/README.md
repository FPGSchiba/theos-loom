# loom

Loom's binary for the server and CLI, and a library (`loom::state_sync`).
For now the binary has the `plan` commands; with no subcommand it prints its help and exits 0.

## Library: `state_sync`

It copies the state in PostgreSQL into the `_state/` mirror files of the planning repo's clone
(the sync's own clone) and pushes them.

- `StateSync::flush` does one round: fetch, reset to the remote branch, render the mirror
  (`loom_plan::mirror::render`), stage only `_state/`, check that something changed, commit and
  push. When the push is rejected it starts again, up to 5 attempts (`PUSH_ATTEMPTS`). It never
  merges, rebases or force-pushes.
- `StateSync::run(shutdown)` removes a stale `.git/index.lock` at start, listens for moves
  (`StateListener`), flushes once, then flushes after a move of its project or a listener
  reconnect. Commits are batched to at most one per interval, measured from the author date of
  the last `_state` commit. A failed flush is retried at the next interval. A
  `CancellationToken` ends it.
- `StateSync::with_components(store)` widens a flush (P06, decision 0035): it also writes
  `_state/<component>/component.toml`, adds recorded compliance stories to the planning repo and
  drops passed ones. A story is written only where `main` has no file (a taken path takes the next
  number; a file holding the recorded text is taken as the sync's own earlier push). A drop sets
  `status: dropped` only while the file's blob is the recorded one. Besides `_state/`, only those
  exact paths are staged (`git_ops::check_allowed`); any other path is `SyncError::OutsideState`
  and nothing is committed. Crash points and retry rules are unchanged.
- `Clock` is the seam for time (`SystemClock` in production), so tests control the interval.

## Tests

`tests/crash.rs` is the crash test: a child process is aborted at every crash point (the ones in
`loom_store::state` and `loom::state_sync`, enabled by the `failpoints` feature), restarted, and
the result is compared with a run without a kill. It takes about 80 to 110 seconds. Like the
other tests that need PostgreSQL it uses `LOOM_TEST_DATABASE_URL`
(see [`loom-store`](../loom-store/README.md)).

## `loom plan check <path>`

Reads the planning repo at `<path>` and checks it. The report goes to stdout, plain text: errors,
then notes, grouped by path, one finding per line, then a count line.

```text
error[broken-reference] components/app/initiative-shop/tickets/epic-cart/epic-cart.md: unknown component "pay"
note[epic-incomplete] components/app/initiative-checkout/tickets/epic-search/epic-search.md:12: the epic has no requirement line
1 error, 1 note
```

`:<line>` is left out when the line is unknown. Exit codes:

| Code | Meaning |
| --- | --- |
| 0 | no errors (notes do not count) |
| 1 | at least one error |
| 2 | `<path>` is not a readable directory (message on stderr), or a command-line usage error |

## `loom plan schemas <dir>`

Writes the JSON schema of every front-matter type (`<name>.schema.json`) into the existing
directory `<dir>` and lists the files. Exit 0, or 2 when `<dir>` can't be written.

## Logging

`tracing` writes to stderr, default level `warn`; set `RUST_LOG` to change it.

Usage errors (unknown subcommand, missing argument) are reported by clap and also exit 2.
