# loom

Loom's binary for the server and CLI, and a library (`loom::state_sync`, `loom::audit_task`).
The binary has the `serve`, `plan`, `kit`, `audit` and `contract` commands; with no subcommand it prints its help and exits 0.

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

- `AuditTask::new(plan, deps, components, states, clock, config)`: the planning repo as a
  `poll::PlanningClone` (read before every audit, never while a poll resets it), a `gate_deps::Deps`
  (GitHub, the App's id, how git signs in to the components, the clones' folder, the secret scan, the
  merged stories), the `ComponentStore`, P02's `StateStore` and a `state_sync::Clock`.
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

## `loom serve --config <file>` (P05)

The server: the planning poller, the reconciler, the state sync and the audit task, all under one
cancellation token (`serve.rs`); when one ends, all end. The start is ordered so that nothing is
touched before the server can work: the configuration is read, a decider is required, the GitHub
App is checked, and only then the database, the network and the containers are reached. Unix only.

- **The config** (`config.rs`, one TOML file, unknown keys are errors): `project`, `data_dir` (absolute),
  `[planning]` (`url`, `branch`), `poll_interval_secs` (60), `shutdown_grace_secs` (30; after it
  the runs still going are cancelled, uncounted, and get up to 30 more seconds to end),
  `state_sync_interval_secs` (60, and never less: TU-02.3), `max_runs` (1), `[kit]`, `model`, `[identity]`, the caps per role, P03's `[run]`, `[audit]`,
  `[decider]`, `[capture]` and `[env]`. `[env]` holds the **names** of the variables with the secrets (database
  URL, Claude token, GitHub token, planning token); a value in a name's place is an error and is
  never echoed. Secrets are read once at start (rotation needs a restart).
- **The host's git** must be 2.48 or newer, and util-linux's `prlimit` must be installed: `serve`
  checks both first and refuses to start otherwise (spec H2, H5). Debian trixie's stock git
  (2.47) is refused, so a deployment there (P19) needs a newer git, from backports or source.
- **The capture** (`driver/capture.rs`, decision 0058, spec §10.2): once a worker's container
  has stopped, Loom never runs git or `gh` on its clone and never reads a file from it. The
  capturer runs `loom kit capture` on the clone in a sandbox (`PodmanCapturer`: no network, no
  environment, no capability, read-only root, only `/work` and `/out` mounted) and Loom reads the
  capture folder `<data_dir>/captures/<run id>/` (bundle, logs, `capture.json`) as untrusted.
  `[capture]` sets `image` (the worker image by default; CI uses a pinned
  `buildpack-deps:trixie-scm` with the build's `loom` mounted, R-ad), `timeout_secs` (120),
  `max_bundle_bytes` (1 GiB), `max_log_bytes` (16 MiB each) and `max_document_bytes` (1 MiB).
  A capture fails the run (`capture: <what>`, and uses its retry) only when the worker's clone
  caused it; anything else is a fault of Loom's at a place, and the capture is made again. After
  the capture the run directory is removed (unless `keep_run_dirs`); the capture lives until the
  run is closed.
- **The stages of a run** (spec P05 §11.4): started, ended, captured, judged, closed, each stored in the
  run's record when it is done. `Driver::run` returns at the worker's end. The reconciler then asks
  for `Step::Settle` (`driver/settle.rs`: capture and verdict), then for the finish, which closes the
  run. Both can be repeated from any point, in any process: they need the record (which also names the
  repository the run works in), the clone, the capture folder and the inspection repository. A run
  the worker failed is closed at its end; so is a refiner or slicer that Loom ended. An implementer
  that Loom ended is captured first. Each pass closes the ended runs nobody needs. At a start
  (`reconciler/recovery.rs`) open records are ended as interrupted, then everything is swept but the
  data of the runs their items still need, then every other run is closed.
- **What runs here** (§11.7): `Driver::running` is the set of runs this process works on. A run enters
  it before its record is written and leaves it once its end is stored, which is tried again until it
  works (`driver/ending.rs`). Slots are counted from it, and an open record outside it is ended as
  interrupted by the next pass (`reconciler/running.rs`).
- **Holds** (§11.2, §11.3): a step that fails for Loom's reasons blocks nothing. `step/fault.rs` tells
  the place of its fault from the typed error; when a repository failed, it asks once more whether that
  repository works, and if it does the fault is the item's. `reconciler/holding.rs` is the one place that
  writes holds, and says by which rule they are moved, counted and ended: each try is written before its
  step runs, a start's holds end as soon as the worker got past their places (`driver/follow.rs`), and what
  a run's end makes wait (a rate limit, a failed sign-in, a missing price, an outage) is written before that
  end is stored. A step that fails ends the other holds it tried, but the account's: an item that is
  refused for good, or a repository that is gone for good, must not keep a shared place held. A planning
  repo that cannot be polled is held too, and the pass goes on from the last poll (`reconciler/polling.rs`).
  A fault that a shutdown caused is none.
- **One server per database.** Holds and open run records name no server and are read without the project:
  a second server on the same database would end the first one's runs as interrupted.
- **Whose failure it is** is told by the typed error, never by a message: what a worker's data causes
  (a bundle git refuses, a tree over its caps or with a path that is too long, a read that ran past
  its time) is a finding of that run, once; anything else is a fault at a place (`driver/faults.rs`,
  `verdict/failed.rs`, `inspect/export.rs`), and the step is tried again.
- **The inspection repositories** (`inspect/`, spec §10.3): one bare repository of Loom's per
  GitHub repository, `<data_dir>/inspect/<owner>/<name>.git`, with fsck on and hooks, fsmonitor,
  attributes, filters and alternates off. A run's capture bundle is copied, fetched into
  `refs/runs/<run id>/{head,snapshot}` under a memory and time cap, and checked against its
  manifest; its prerequisite, the run's base, is pinned as `refs/runs/<run id>/start` before the worker
  starts; host-side checks and pushes read only these refs. The verdict (`CapturedView`), the
  refiner's and slicer's pushes (from this repository, limited by H4) and the slicer's commit
  (H11) all work here. Fetches into one repository hold
  its lock (`InspectRepo::lock`); a `gc` must hold it too.
- **The mirrors fsck their history** (`fetch.fsckObjects`, spec H4): a repository whose old
  commits have fsck errors fails its first clone. For a legitimate one, list those objects in a
  file and point the mirror at it with `fetch.fsck.skipList` (git's own escape hatch).
- **The decider seam** (`loom_core::decider`): every question and approval goes through the
  `Decider` trait. P05 ships no production decider, so `serve` refuses to start without one; P11
  brings the first. The test stand-in (`tests/support/stand_in.rs`) is for tests only (decision 0043).
- **The loop**: `poll` reads the planning repo (its own clone, kept whole by `whole_clone`: a
  clone a kill left half-made is cloned again), `facts` gathers the facts of a pass from the poll
  and PostgreSQL, `reconciler` calls `loom_core::reconcile::decide`, and `step/` runs each
  step in its own module (intake, review and merge of the slicing PR, start, finish of slicer,
  refiner and implementer, PR state, block). An epic's content is its file, its `tickets.toml`
  and the set of its stories; when Loom's slicing merge is recorded, `step/slicing_seen.rs` marks
  the new content seen unless Jann changed the epic meanwhile. At most one slicing is out per
  planning repo, from its slicer's start until its pull request is merged or closed
  (`loom_core::reconcile`, `rules/slicing.rs`): two would hand out the same keys. The epic that waits
  is logged with the one it waits for. Before Loom merges a slicing, `step/slicing_fits.rs` runs
  `loom plan check` on what the merge would make of the branch as it is now; a clash returns it.
- **GitHub**: `github.rs` runs `gh` with the repository named on every call, in `<data_dir>/gh`
  (never a clone), with a cleared environment (`PATH`, `HOME`, `GH_CONFIG_DIR`, `GH_TOKEN`), for two
  minutes at most, and with bodies and comments on stdin. It works with `gh` 2.46 (Debian trixie). The planning
  repo's calls use the planning token (`StepDeps::gh_for`), the component repositories' the
  workers' token.
  `driver/` runs one worker: it prepares the clone and the planning copy (its files and their
  hashes go into the run record, TU-05.5), starts the run, records its events and stores the run's
  end. What the verdict asks GitHub is tried again for a moment; a run that still has no verdict is
  judged on a later pass. A restart marks open runs interrupted (recorded, not counted against the
  item); after three such runs of a step in a row the next one waits an hour, then longer, up to a
  day (`loom_core::reconcile`, `row.rs`). That wait is the item's hold.
- **The decider's socket** (`decider_socket.rs`, `decider_mcp.rs`): each run has a socket; the
  `loom` binary in the worker image is the MCP shim that forwards `ask_decider` calls to it.
  Every call is logged and stored. A run has 16 connections at once, 200 calls, and 64 KiB for
  the texts of a call.
- **The tokens** reach git through `loom_run::git_auth`, in git's environment only, never through a
  URL, an argument or a clone's configuration. The planning token reads and writes the planning repo
  (a slicer's clone included) and never reaches an agent; the workers' token reads the component
  repositories and the kit, so with private ones it must have access to them.
- **The rule is enforced in code** (spec §10.7): `loom-run`'s guard refuses host git under
  `<data_dir>/runs/`, `tests/no_host_git.rs` fails on any `Command::new` outside an allowlist,
  and `tests/steps/hostile_clone.rs` runs a story whose worker leaves a hostile clone (fsmonitor,
  filters with `.gitattributes`, `core.hooksPath`, an include, alternates, a nested repository
  with hooks, `gpg.program`, other program-valued keys, symlinked logs and a FIFO in
  `.git/loom/`): captured, judged, pushed and its pull request completed, no trap writes its marker
  on the host. Every marker is attributed: the markers folder is checked empty after each step,
  and markers found when a capture starts fail the test. With the Podman capturer (Linux, CI) no
  marker appears at all, the capture's included: the proof of the sandbox. With `LocalCapturer`
  the capture is a host process and trips traps (expected; it shows they are live), and no host
  step before or after it trips any; the sandbox is not proven there. A control test shows every
  armed trap fires when the host runs ordinary git in such a clone.
- **Tests**: the loop end to end with a fake Claude CLI (`tests/steps/loop_fake.rs`), the steps,
  the driver, `serve` and the socket (Linux), and the live loop below.

## Tests

`tests/crash.rs` is the crash test: a child process is aborted at every crash point (the ones in
`loom_store::state` and `loom::state_sync`, enabled by the `failpoints` feature), restarted, and
the result is compared with a run without a kill. It takes about 80 to 110 seconds. Like the
other tests that need PostgreSQL it uses `LOOM_TEST_DATABASE_URL`
(see [`loom-store`](../loom-store/README.md)).

## The worker image

`images/worker/Containerfile` (spec P05 R-t) is what every run starts in: Debian trixie slim (the
digest of P03's test image), a user whose uid is the build argument `UID`, `git`, `gh` (Debian's
package), `curl`, `uv`, `rustup` without a toolchain (a repository's `rust-toolchain.toml`
installs its own through the proxy), the Claude CLI by its native installer (always the latest
release, T14; P03 records the version of every run) and `loom`, copied from the build context.
No Podman, no Node. Build it on Linux from a folder that holds the `loom` binary of the same build
(it must run on Debian, so build `loom` on Linux):

```sh
cargo build -p loom
ctx=$(mktemp -d) && cp target/debug/loom "$ctx/loom"
podman build --build-arg UID=$(id -u) -f images/worker/Containerfile -t localhost/loom-worker "$ctx"
```

`tests/worker_image.rs` builds it that way and asks every tool for `--version` (Linux with Podman,
so on CI; the build needs the network for the installers).

## The live loop test

`tests/loop_live.rs` runs the story loop on GitHub (spec P05 R-u, decision 0044). It is ignored:
it needs a Claude login, Podman, the network and the sandbox repos, and it spends usage. Run it by
hand on Linux:

```sh
cargo nextest run -p loom --test loop_live --run-ignored only
```

The sandbox repos are private: `FPGSchiba/loom-sandbox-planning`
(<https://github.com/FPGSchiba/loom-sandbox-planning>, the fixtures in
`tests/fixtures/sandbox/planning/`) and `FPGSchiba/loom-sandbox-component`
(<https://github.com/FPGSchiba/loom-sandbox-component>, the fixtures in
`tests/fixtures/sandbox/component/`; the component `sandbox-review` shares it). The planning
fixture names the component repo by `@REMOTES@/sandbox/component.git`; the test and the first
commit resolve it to the GitHub URL.

Variables it needs (names only; the values are never in a file or an argument):

- `LOOM_CLAUDE_TOKEN`: the Claude sign-in token (`claude setup-token`), handed to the workers as
  `CLAUDE_CODE_OAUTH_TOKEN`.
- `LOOM_WORKER_GITHUB_TOKEN`: a GitHub token that can push, open and close pull requests in both
  sandbox repos; the workers get it as `GH_TOKEN`, and the test uses it for `gh` and git.
- `LOOM_PLANNING_TOKEN`: a GitHub token that can push to and clone the planning sandbox repo.
- `LOOM_TEST_DATABASE_URL`: a PostgreSQL server for the throwaway database (`cargo xtask db up`
  prints it).

What it does: it closes leftover pull requests, deletes leftover `story/*` and `loom/slice-*`
branches and restores both repos to the fixtures with a new commit on `main` (never a force push);
builds the worker image; runs the server's reconciler in this process with the test stand-in as the
decider and the pinned kit, one run at a time, until the story `SB-2` has its pull request and the
`auto` epic `SB-3` is `active`; then asserts TU-05.1, 05.2, 05.3 and 05.6 on GitHub. The restore marks the backlog story `SB-4` and the review epic `SR-1` as `loom: paused` in the
restored planning tree (the fixture itself is unchanged), so only `SB-2` and `SB-3` start worker
runs; `SB-2`'s epic `SB-1` gets its intake first, a decider call that spends no Claude usage. Once
`SB-3` is `active` the test marks it `loom: paused` on `main`, so no refiner of its new stories is
paid for. It stops at once when Loom holds a place that every run shares (the host, the account, the
decider, a repository), and says which and why, so that no paid run is repeated against it.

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
The run records come from the store at `LOOM_DATABASE_URL` too; without it `loom contract` stops
with exit 2 instead of taking a run's PR for one without a run. There are no approvals until P07: no
PR counts as approved. Exit codes: 0 no rule fails, 1 a rule fails, 2 the repository, the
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
| `loom kit hook <session-start\|pre-tool-use\|post-tool-use\|stop>` | handles a Claude Code hook: JSON on stdin, the answer as JSON on stdout. Reads `LOOM_ROLE`, `LOOM_BRIEF` and `CLAUDE_PLUGIN_ROOT`; without a role it prints nothing | always 0; in worker mode a failure of the hook itself is a denial or a block on stdout |
| `loom kit check --role <role> --brief <file> --work <dir>` | runs the role's end-of-run check and prints `fail: <what>` and `note: <text>` lines | 0 pass, 1 failures, 2 unreadable brief or the check could not be made |
| `loom kit keys <dir>` | gives every new story of the planning repo at `<dir>` its key and prints `<key> <path>` per story | 0, or 2 when nothing could be assigned (nothing is written) |
| `loom kit provision <dir> --kit <kit-dir>` | copies the kit's `BMad` runtime scripts into the planning copy `<dir>` and prints the written paths | 0, or 2 |
| `loom kit schemas <dir>` | writes `brief.json`, `ask-decider.json` and `decider-reply.json` into the existing directory `<dir>` and prints the paths | 0, or 2 when `<dir>` can't be written |
| `loom kit decider --socket <socket> --log <file> [--max-document-bytes <n>]` | serves the `ask_decider` MCP tool on stdio inside the worker's container: forwards each call over the run's socket (an approval with its document's text) and appends it to the ask-decider log. Unix only | 0 when the client closes, 2 when it can't serve |
| `loom kit capture --out <dir> --base <sha> --branch <branch> --run <id> [--max-log-bytes <n>]` | turns the clone in the current directory into data, inside the capture sandbox: `run.bundle` (`refs/loom/head` and a `refs/loom/snapshot` of the work tree, base as prerequisite), copies of `.git/loom/*.jsonl` (regular files only, capped) and `capture.json`; prints the snapshot sha. Fails unless `HEAD` is on `<branch>` | 0, or 2 with `loom: capture: <why>` |

`<role>` is `slicer`, `refiner` or `implementer`; an unknown role is a usage error (exit 2).

## Logging

`tracing` writes to stderr, default level `warn`; set `RUST_LOG` to change it.

Usage errors (unknown subcommand, missing argument) are reported by clap and also exit 2.
