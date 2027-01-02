# loom-run

Loom's library for containers, worktrees and Claude Code runs (phase P03).

## What a run does

`Runner::start(spec)` returns a cancel handle and a stream of typed `RunEvent`s
(`loom_core::run`). One run, step by step:

1. **Check.** Podman must run rootless; otherwise the run is refused.
2. **Clone.** The story's repository is fetched into a shared mirror under `data_dir`, then
   cloned with `git clone --local --no-hardlinks` (a run cannot change the mirror) and without tags (a worker can push one named as a branch) into the run's own directory, `<data_dir>/runs/<run id>/work`.
   The story branch is checked out, or created from the default branch. No two runs share a
   clone. Every git call that reaches a remote ends when it stays below 1 KiB/s for 60 s, and
   is killed when it runs longer than its limit: 5 minutes for a fetch, 30 minutes for a first
   clone of a mirror or a kit version. When a fetch fails for any reason (a time-out, or lock
   files a killed git left), the mirror is dropped and cloned afresh in the same run, once.
3. **Kit.** The workflow kit is checked out once per pinned version, read-only.
4. **Network.** The run gets its own internal network (no route out) and its own Squid proxy,
   which is the only way out: public HTTP(S) destinations are allowed, private and configured
   ranges are blocked, and every destination becomes an `Egress` event.
5. **Container.** One rootless container from the configured image, labelled `loom.run=<id>`,
   alive as long as the run. The clone is mounted at `/work`, the kit read-only at `/kit`, the
   proxy is set in `HTTP_PROXY`/`HTTPS_PROXY`, and credentials pass by name, never by value.
   `claude update` and `claude --version` run first; then
   `claude -p --output-format stream-json --verbose --dangerously-skip-permissions --plugin-dir /kit`
   with the prompt on stdin.
6. **Read.** Every stdout line is parsed into a typed event and both stdout and stderr are kept
   byte for byte in the raw stream store (PostgreSQL, through `loom-store`). Usage is counted per
   model and kind and checked against the run's caps.
7. **Stop.** The run ends when the CLI exits, on a cap, a rate limit, an authentication failure
   or a cancel. Everything labelled with the run is removed, and the run ends with
   `RunEnded { cause }`.
8. **Clean up.** The run directory is removed unless `keep_run_dirs` is set. A computed spend
   that differs from the CLI's own by more than 5 % is a `SpendMismatch` event.

The runner talks to a `Launcher`: `PodmanLauncher` (Linux only) runs the above in containers;
`LocalLauncher` runs the CLI as a local process (every platform; tests and debugging).

### After a crash or restart: `sweep()`

A run's containers and networks are removed through the run's id, which only the Loom process
that started it knows. When Loom crashes or restarts mid-run, the worker (`sleep infinity`), the
CLI in it, the run's Squid and its network stay. `PodmanLauncher::sweep()` removes everything
carrying the label key `loom.run`, of any run; removing a worker also ends the CLI that ran in
it. **The Loom service must call `sweep()` once at its start, before it starts any run** (the
service is a later phase): a sweep ends every run that is still going.

The data dir keeps leftovers too: each run's directory under `<data_dir>/runs` (a full copy of
the repository), dropped (`mirrors/*.dead-*`) and half-made (`mirrors/*.partial`) mirrors, and
half-made kit checkouts (`kits/*/*.partial`). Only a live run's end removes them.
`Workspace::sweep(&config, &keep)` removes them all on every platform, read-only kit files included,
and keeps the mirrors, the finished kit versions and the directories of the runs in `keep`, whose
work is not captured yet; with `keep_run_dirs` set it keeps every run directory. **The service calls
it once at its start too, after `PodmanLauncher::sweep()` (so no container still holds a run's files)
and before any run**: it deletes the clones of runs that are still going and not in `keep`.

## The image contract

The worker image Loom runs (`image`) must provide:

- a **non-root user**: the CLI runs as the user that owns the clone on the host
  (`--userns=keep-id --user <uid>:<gid>`), never as root;
- `git` and `sh`, and `sleep` (the container lives as `sleep infinity` under `--init`);
- the **Claude Code CLI installed by Claude's native installer under that user's home**, on the
  `PATH` as `claude`, so that `claude update` can replace it at the start of every run.

For the workflow kit (phase P04) the worker image of P05 must also provide the tools the kit's
hooks and checks call: `loom` (the kit's hooks run `loom kit hook` and `loom kit check`), `uv`
(the PO's `tickets.py` runs under it) and `gh` (the implementer opens its pull request with it,
and the implementer check asks it for the pull request). P04 does not build that image; its live
test mounts `loom` and a stub `gh` into a test image instead (see "Running the live test").

## The workflow kit (phase P04)

The kit (`.claude-plugin/plugin.json`, hooks, overlays, vendored skills) is the plugin of every
worker run. Loom's side of it is in this crate.

### Hooks: `hook::handle(event, &HookEnv, stdin) -> HookOutput`

`loom kit hook <event>` calls it. It always exits 0; the decision is the JSON on stdout. Without
`LOOM_ROLE` (a planning session) every event prints nothing. In worker mode every failure of the
hook itself (bad role, bad stdin, no brief, no kit root) becomes a denial, a block or a context
line carrying the error, never a silent allow. One module per event.

| Event | Does | Prints |
| --- | --- | --- |
| `SessionStart` | puts the kit's `overlay/common.md` and `overlay/<role>.md`, the brief's summary and the kit's version in as context (cut to Claude Code's 10 000 character limit, the overlay first) | `hookSpecificOutput.additionalContext` |
| `PreToolUse` | denies `WORKER_DISALLOWED_TOOLS` (pointing at `ask_decider`), a `Skill` of a removed skill (with `LOOM_POINTER`), and in the implementer role a subagent start built from the final-reviewer template, and every subagent start until the worker has loaded the skill `loom-kit:subagent-driven-development` (decision 0040); logs every implementer subagent start and that skill load | `permissionDecision: deny` with a reason |
| `Stop` | runs the role's check (below); a failure blocks the end and lists the failures. A slicer's hook first runs `keys::assign` on the output directory | `decision: block` with a reason |

The stop hook must not loop: blocks are counted in `<git dir>/loom/stop-blocks` of the work tree
(it survives between hook calls, not between runs), and after `MAX_BLOCKS` = 3 blocks the end is
allowed. When the counter cannot be read or written, the hook blocks once and allows the end when
the CLI's `stop_hook_active` says it already blocked.

### Checks per role: `check::run(role, &brief, work) -> Report`

A `Report` has `failures` (what is undone, one sentence each; the check passes when empty) and
`notes`. A `CheckError` means the check itself could not be made (wrong role in the brief, a brief
path outside the work tree, `git` or `gh` not running). `loom kit check` prints `fail: ...` and
`note: ...` lines and exits 0 on a pass, 1 on failures and 2 on a `CheckError`.

| Role | Passes when |
| --- | --- |
| refiner (R-k) | the design and plan files of the brief exist and are committed, and the plan quotes every criterion `<id> <text>` verbatim (line ends, trailing whitespace and indentation are normalised) |
| implementer (R-l, R-u) | no uncommitted changes, `@{u}` equals `HEAD`, an open pull request for the branch (`gh pr view --json state,headRefName`), at least one allowed task-implementer start and one allowed task-reviewer or re-review start in the dispatch log (decision 0038), and no allowed final-reviewer start. The note reads `per-task reviews: <n>, final review: none, <b> blocked, other: <o>` |
| slicer (R-m) | the output directory (the planning copy) is a valid planning tree, every new story of the brief's epic that is not dropped has a `key` and says `origin: sliced`, and no new story sits outside that epic |

`run_with` takes the pull request lookup as an argument: the one seam, so tests need no `gh`.

### The dispatch log

The implementer's subagent starts are logged to `<git dir>/loom/dispatches.jsonl` (never
committed): the role, the template, whether the hook allowed it, and the time. `dispatch::classify`
tells which of the four superpowers prompt templates (`task-implementer`, `task-reviewer`,
`re-review`, `final-reviewer`, else `other`) a subagent prompt was built from, by the template's opening phrase, which `Openings`
derives from the kit's own copy of the template at run time (decision 0039): the first line under
`prompt: |` of the first fenced block, cut at the first `:`, `.`, `,` or `;`, at a word with `[`
and at a single upper-case letter (`You are implementing Task`). A prompt matches when it holds
the phrase, compared lower-cased with every run of whitespace as one space, so the controller's
hard wraps and condensed prose do not matter. A phrase of fewer than three words, or two phrases
where one holds the other, is an error. Only the final reviewer is denied, and before the skill
below is loaded every start is.

The skill gate (decision 0040): when the implementer calls the skill `subagent-driven-development`
of the kit (`loom-kit:subagent-driven-development` or the bare name), the hook appends
`{"role","skill","at"}` to `<git dir>/loom/skills.jsonl` (never committed). Until that record
exists, every implementer `Agent`/`Task` start is denied ("load the skill ... first") and is
still logged to the dispatch log as `allowed: false` with its classified template. A failed write
of the skills log is a denial. The refiner, the slicer and a run without a role are not gated.

### Provisioning

`provision::provision(dir, kit)` copies `BMad`'s runtime scripts from the pinned kit into a
planning copy, as `bmad setup` would: the ten shared scripts (`SHARED_SCRIPTS`) to
`_bmad/scripts/`, and each module's `scripts` declared in the kit's `bmod.toml` files to
`_bmad/<code>/scripts/`. Config under `_bmad/` is never touched. `loom kit provision` calls it.

### The kit's version

`Kit::prepare` clones each pinned version once (`--depth 1`) and reads
`.claude-plugin/plugin.json`. A ref `kit-v<x>` must match the manifest's `version`, otherwise the
run is refused (`KitError::VersionMismatch`); a branch is taken as it is. The run's `Kit` event
carries the repository, the pinned ref and the manifest's version (`kit_version`).

### `RunSpec.env` and `RunSpec.mounts`

`RunSpec::validate(&config)` refuses a bad spec before the run starts.

- `env`: extra environment variables of the CLI (names and values, never secrets). A name must be
  a plain variable name (`[A-Za-z_][A-Za-z0-9_]*`) and not reserved: `KIT_DIR`, the proxy variables
  (`HTTP_PROXY`, `HTTPS_PROXY`, `http_proxy`, `https_proxy`) and every name in `credentials`. A
  worker run sets `LOOM_ROLE` and `LOOM_BRIEF` here.
- `mounts`: `{ host, container }` pairs, mounted read-only (`:ro,z`). `host` is absolute and UTF-8,
  with no `:` or `,` in it; `container` is an absolute path without `..`, `:`, `,` or `\`. The
  local launcher ignores them.

## What P05 added

- The guard (decision 0058, spec §10.7 point 2, H7): `Runner::new` registers `<data_dir>/runs` as
  the runs root, and every git `loom_run::git` builds (all entries: `run*`, `command`,
  `capped_command`, the blocking ones) is refused with `GitError::WorkerClone` when its working
  directory, any argument (`-C`, `--git-dir`, `--work-tree`, `include.path=`, a positional path, a
  `file://` URL) or an explicit `GIT_*` variable resolves under it (`clone_guard`: canonicalised,
  symlinks and `..` resolved). Git starts with a cleared environment and an allowlist (`git_env`:
  no `GIT_DIR`, `GIT_CONFIG_*`, ...; nor `SSH_AUTH_SOCK` or `GIT_SSH_COMMAND`, so git over SSH
  with an agent doesn't work from Loom, while HTTPS with `GitAuth`'s explicit credential is
  unaffected). `jsonl`'s readers refuse the same root. `UnstartedClone` is checked too, but may name
  its own run directory, before the start. Relative words also resolve against every `-C` step. A
  word a worker influences (a branch name, a path) that holds an absolute path under the runs root
  makes that call fail loudly with `GitError::WorkerClone`; it is never run. `crates/loom/tests/no_host_git.rs` fails on any
  `Command::new` in production code (parsed with `syn`, test code dropped by its `cfg`) outside a
  short allowlist of modules.
- `decider_log`: the run's log of decider calls (`append`, `read`, `answered`), which the refiner's
  check reads to count answered questions. It and the dispatch log are read through `jsonl`, which
  opens only a regular file (no symlink, FIFO or device) and reads at most 16 MiB: the logs are in
  the worker's clone, and are read inside the container or from a capture, never from the clone on
  the host. `clone_hooks` writes the `commit-msg` hook that adds the `Loom-Story` and `Loom-Run` trailers.
- The clone before and after its start (decision 0058, spec §10.7): `Workspace::prepare` returns
  an `UnstartedClone`, Loom's own; the setup before the start (P03's branch switch, the hook, the
  base commit) runs through `UnstartedClone::git`. A launcher calls `start()`, which leaves a
  `WorkerClone`: no path, no `Deref`, no git outside this crate (compile-fail doc tests). For the
  capture `WorkerClone::ended` finds it again by the run's id, in any process.
- `capture`: `PodmanCapturer` (Linux) runs `loom kit capture` on a `WorkerClone` in a container
  with no network, environment or capability, a read-only root, process, memory and file caps,
  and only `/work` and `/out` mounted (`nosuid,nodev,noexec`); `LocalCapturer` runs the same
  command as a process. `capture::read` reads the capture folder as untrusted: its total size
  first, then every file through `openat2` without following a link. `CaptureError` says whose fault a
  failure is: the worker's clone causes `Timeout`, `Failed` and `Invalid`, everything else is Loom's (a
  container that never started is `Start`), and the capture can be made again. The capture tests run both capturers
  (`crates/loom/tests/capture.rs`; Podman with the pinned image of
  `crates/loom/tests/support/capture_image.rs`); the hostile-clone test
  (`crates/loom/tests/steps/hostile_clone.rs`) proves end to end that nothing of a worker's clone
  runs on the host, with the cases the removed `clone_git` tests covered (fsmonitor, filters,
  signing, hooks, unknown program-valued keys, includes, alternates).
- Checks: the refiner's check also needs a `Decisions during refinement` section that matches the
  decider's answers and a `What exists` section (decision 0048) (`check/refiner/`); `check::gh` and
  `check::git` take the pull-request and clone views the loop needs.
- Hooks: `post_tool_use` records the dispatch of the Agent tool; the dispatch log and `answers`
  (`latest_builder_check`) carry the builder check the stand-in answers from. The test stand-in
  decider itself is in `crates/loom/tests/support/stand_in.rs` (tests only; production has none
  until P11).
- The kit pin: `tests/fixtures/kit.toml` pins `kit-v1.2.0` of the fork.

## Configuration

`RunConfig`, from TOML (unknown keys are an error):

| Key | Meaning | Default |
|---|---|---|
| `data_dir` | mirrors, kit checkouts and run directories live under it | required |
| `podman` | the Podman binary | `podman` |
| `image` | the worker image (see the contract above) | required |
| `proxy_image` | the Squid image, by digest | required |
| `egress_network` | the network the proxy reaches the outside through; created when missing | `loom-egress` |
| `blocked_ranges` | address ranges (CIDR) blocked on top of the fixed private ones | `[]` |
| `credentials` | names of environment variables passed into the container; never values | `[]` |
| `prices.url` | the public price list (LiteLLM's JSON) | LiteLLM on GitHub |
| `prices.overrides.<model>` | prices per token that replace the list's: `input`, `output`, `cache_write_5m`, `cache_write_1h`, `cache_read` | none |
| `keep_run_dirs` | keep the run directory after the run | `false` |

`RunSpec` describes one run: the story key, the repository URL, the story and default branches,
the kit (repository and version), the prompt, the model, extra CLI arguments and the caps
(`input_tokens`, `output_tokens`, `cache_write_tokens`, `cache_read_tokens`, `spend_usd` and
`wall_time_secs`, each optional), and the run's `env` and `mounts` (see "The workflow kit").

## Tests

The tests that need PostgreSQL read `LOOM_TEST_DATABASE_URL`; see `loom-store`'s README for the
throwaway database. They fail without it; they never skip.

The fake CLI `examples/fake_claude.rs` stands in for Claude Code; Cargo builds it with the tests.
The local tests run everywhere. The container tests (`tests/containers.rs`, `tests/egress.rs`,
`tests/full_run.rs`) are Linux only and need rootless Podman; CI runs them on `ubuntu-latest`.

### Container tests on Windows, in WSL

In a WSL distribution (Ubuntu, for example) with Rust and Podman:

```sh
sudo apt-get install -y podman uidmap slirp4netns
podman info --format '{{.Host.Security.Rootless}}'   # must print true
export LOOM_TEST_DATABASE_URL=postgres://postgres@localhost:5432/postgres
cargo test -p loom-run   # every test of the crate, the fake CLI included
```

Run them as your normal user, never with `sudo`: the runtime refuses a Podman that is not
rootless. The first run pulls the pinned test images (Debian and Squid), which takes a while.

## Running the live test

`tests/kit_live.rs` runs a real Claude Code refiner and implementer on a sandbox story with the
pinned workflow kit (phase P04, decision 0027). Both cases are `#[ignore]`d: they spend usage and
need a Claude login, rootless Podman, network and PostgreSQL. Nothing in CI runs them; Jann runs
them by hand on a Linux box (or WSL) after the review:

```sh
export CLAUDE_CODE_OAUTH_TOKEN=...            # from `claude setup-token`, passed by name
export LOOM_TEST_DATABASE_URL=postgres://postgres@localhost:5432/postgres
cargo build -p loom                           # the `loom` binary the shims call
cargo nextest run -p loom-run --run-ignored only -E 'binary(kit_live)'
```

One case alone: add it to the filter, e.g. `-E 'binary(kit_live) & test(an_implementer)'`.

What it builds and mounts:

- **The stub `ask_decider` server** is the example `examples/stub_decider.rs` (an `rmcp` stdio
  server, `rmcp` is a dev-dependency only). It is an example, like the fake CLI, so
  `cargo build --tests` and `cargo nextest` build it without a feature flag. Its input schema is
  `loom_core::kit::AskDecider`; it answers `Approved` to an approval and `Answered` to a
  question, always `decided_by: stand-in`, and appends each call as a JSON line to
  `STUB_DECIDER_LOG` (the test sets it to `/work/.git/loom/ask-decider.jsonl`). The reply logic
  is the plain function in `tests/support/decider_reply.rs`, tested in `tests/stub_decider.rs`.
- **The image** is built by the test from `tests/fixtures/live/Containerfile`: P03's test image
  (same Debian digest) plus `git`, `curl` and Claude's native installer, under a user whose uid is
  yours (`--build-arg UID=$(id -u)`), tagged `localhost/loom-kit-live:1`. `loom`, the stub decider
  and a stub `gh` (`tests/fixtures/live/gh.sh`, records every call, finds `pr create` wherever
  the flags stand) are mounted read-only into
  `/usr/local/bin` through the run's `mounts`, not copied into the image, so the runtime needs no
  change.
- **The `loom` binary** is `target/<profile>/loom`, or the file `LOOM_LIVE_BIN` names. It runs
  in a Debian trixie container, so it must be built against a glibc no newer than trixie's (2.41):
  build it on the same Debian base, or set `LOOM_LIVE_BIN` to a musl build
  (`cargo build -p loom --target x86_64-unknown-linux-musl`).
- **What stays after a run.** The test's temporary directory is kept, also when the test fails,
  and the run keeps its clone (`keep_run_dirs`). Next to the clone the test writes
  `events.jsonl`, every event of the run as one JSON line (the whole stream: the test database
  that holds the raw stream is dropped at the end of the run). It prints the paths of both, every
  tool call (with the skill or subagent it names), the dispatch log, the stub decider's calls and
  the stub `gh`'s calls. The directories stay under `/tmp` until you remove them.
- **The sandbox** is a tiny shell project (`cart.sh`, `test.sh`), because the image has no Rust
  toolchain. The refiner case refines the `valid` planning fixture's story `APP-2`. The implementer
  case is independent of it: it commits a design and a plan of its own into the sandbox remote.
- **The push.** `origin` of a run's clone is `repo_url`, a host path the container cannot reach,
  and the run's extra mounts are read-only. The runtime is not changed for this; instead the
  implementer's prompt starts with two commands that make a bare repository in the container's
  `/tmp` and point `origin` at it (`git init --bare` and `git remote set-url`). The push and the
  stop hook's "pushed" check then work against that repository. The prompt, not the runtime, does
  this: a model that skips the step fails the PR check, which is a finding about the prompt.
  Beyond that step the prompt only names the role and the story; how to build, review and
  finish comes from the kit's rules, as in a real run. (An earlier prompt spelled out
  "implement, commit, push, open a PR", and the model followed that recipe instead of the
  role's subagent-driven-development.)
