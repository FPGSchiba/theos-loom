# loom

Loom's binary for the server and CLI, and a library (`loom::state_sync`, `loom::audit_task`).
The binary has the `plan`, `kit`, `audit` and `contract` commands; with no subcommand it prints its help and exits 0.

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

## Library: `audit_task`

The nightly audit and the re-audit after a merge (P06 §5.8, decision 0034). P05's server starts
it; there is no config file (R-v): `AuditConfig { nightly_at, paused_poll }`, default 03:00 UTC
and 5 minutes.

- `AuditTask::new(plan, deps, components, states, clock, config)`: the planning repo's path (read
  before every audit), a `gate_deps::Deps` (GitHub, the App's id, the clones' folder, the secret
  scan, the merged stories), the `ComponentStore`, P02's `StateStore` and a `state_sync::Clock`.
- `AuditTask::run(cancel)` audits every component of the plan at `nightly_at`, and every
  `paused_poll` runs `git ls-remote` on the default branch of each drift-paused component; a head
  other than the audited one is a merge, and that component is audited. The audited head is the
  ref `refs/loom/audited/<branch>` in Loom's clone, written only after an audit's drift handling
  went through, so a fetch by `loom audit`, `loom contract` or a failed audit hides no merge. A
  failing audit is logged; the loop goes on. There is no catch-up: a task started after
  `nightly_at` waits for the next night.
- `AuditTask::audit_component(id)` audits once (`audit_cmd::audit`, shared with `loom audit`) and
  returns a `DriftOutcome`. A failing rule pauses the component with `Drift { rules }` (one pause,
  its rules updated, R-l), idempotency key `audit:<component>:<head>` (`:<n>` appended when the head
  already used it for another change). R3 gets a draft `settings` story, every other failing rule
  a `files` story, each only when none of its kind is open (R-m, R-o); a story merged in the state
  store, or dropped in the plan, is closed `final` first, so a new one opens. Keys follow R-n and
  skip every key recorded in the store, also the one given out earlier in the same audit. A passing
  audit clears the drift cause and closes the open stories `passed`, for the state sync to drop;
  a `files` story with a run under way (a state other than `queued`) is left (R-p). Auditing a head
  again changes nothing.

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

## `loom audit <repo>` and `loom contract <repo> <pr>`

The repo contract (`docs/repo-contract.md`) from the command line. `<repo>` is a component id
when `--plan <planning-repo>` is given (its repository, default branch, stories and forbidden
paths come from the planning repo), else `owner/name` (cloned from GitHub; the default branch is
the one the clone's `HEAD` names). `--data-dir <dir>` (env `LOOM_DATA_DIR`, default `.loom-data`)
holds the clones; `--json` prints the report as JSON instead of the table. `loom contract` posts
the check run `loom-contract` only with `--post`.

There is no config file (R-v). The Loom GitHub App comes from the environment (R-r):
`LOOM_GITHUB_APP_ID` and `LOOM_GITHUB_APP_KEY_FILE` (the path of the key, see
[`loom-gate`](../loom-gate/README.md)). With `--plan`, `loom audit` reads R4's merged stories
from the state store at `LOOM_DATABASE_URL`; without it the audit stops with exit 2 and says so,
rather than pass R4 with those stories unchecked. `loom contract` doesn't read them.
Until P05 and P07 there are no run records and no approvals: every PR is treated as having no
run, and none is approved. Exit codes: 0 no rule fails, 1 a rule fails, 2 the repository, the
plan or GitHub can't be read, the App is not installed on the repository or its key file is
missing (the message names the repository and the missing piece, never the key).

Library entries: `loom::audit_cmd::run(args, deps, out)` and `loom::contract_cmd::run(...)` take a
`loom::gate_deps::Deps` (GitHub, run records, approvals, merged stories, clone URL), so tests
inject the fakes of `loom_gate::testing`; `execute` builds the production `Deps` from the
environment. Tests: `tests/audit_cli.rs`, `tests/contract_cli.rs`; the audit task's in
`tests/audit_task.rs`, with a clock the test moves by hand.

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
