# loom

Loom's binary for the server and CLI, and a library (`loom::state_sync`).
The binary has the `plan` and `kit` commands; with no subcommand it prints its help and exits 0.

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

## `loom kit ...`

The commands of the workflow kit (phase P04); the kit's hooks and the controller call them. The
library code is in `loom-core`, `loom-plan` and `loom-run`, see their READMEs. Exit codes follow
`loom plan`: 0 success, 1 findings, 2 the command could not run (message on stderr).

| Command | Does | Exit |
| --- | --- | --- |
| `loom kit hook <session-start\|pre-tool-use\|stop>` | handles a Claude Code hook: JSON on stdin, the answer as JSON on stdout. Reads `LOOM_ROLE`, `LOOM_BRIEF` and `CLAUDE_PLUGIN_ROOT`; without a role it prints nothing | always 0; in worker mode a failure of the hook itself is a denial or a block on stdout |
| `loom kit check --role <role> --brief <file> --work <dir>` | runs the role's end-of-run check and prints `fail: <what>` and `note: <text>` lines | 0 pass, 1 failures, 2 unreadable brief or the check could not be made |
| `loom kit keys <dir>` | gives every new story of the planning repo at `<dir>` its key and prints `<key> <path>` per story | 0, or 2 when nothing could be assigned (nothing is written) |
| `loom kit provision <dir> --kit <kit-dir>` | copies the kit's `BMad` runtime scripts into the planning copy `<dir>` and prints the written paths | 0, or 2 |
| `loom kit schemas <dir>` | writes `brief.json`, `ask-decider.json` and `decider-reply.json` into the existing directory `<dir>` and prints the paths | 0, or 2 when `<dir>` can't be written |

`<role>` is `slicer`, `refiner` or `implementer`; an unknown role is a usage error (exit 2).

## Logging

`tracing` writes to stderr, default level `warn`; set `RUST_LOG` to change it.

Usage errors (unknown subcommand, missing argument) are reported by clap and also exit 2.
