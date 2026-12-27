# P05 · Story loop end to end — phase spec

Status: approved by Jann (decider approval, trial step 1) · 3 Dec 2026; §10 (decision 0058) approved by Jann · 23 Dec 2026
Source: `docs/specs/00-umbrella.md` §9 P05, with §3.1 (life of an epic), §3.2 (who writes what),
§4 (workflow kit), T3–T6, T11 and T14, read at umbrella **version 11** (the edits of decision
0043, in the protected PR of §3). Scope and acceptance criteria come from there; this spec decides how.

## 1. Goal

After P05, Loom's service runs the life of a story by itself, from a planning repo to a PR:

- `loom serve` polls the planning repo, keeps each epic and story in its state machine (P02), and
  starts workers in containers (P03) with the pinned kit (P04);
- a **reconciler** decides, on every pass, the next step of every epic and story: intake, slicing,
  a refiner run, a fresh implementer run, a retry, or `blocked`;
- workers reach the decider through `ask_decider`, served by Loom over a Unix socket mounted into
  the container;
- every run leaves a **run record** and its typed events in PostgreSQL, from which the contract
  (P06's `RunLookup`) and the tests read;
- an epic without stories is sliced into a planning-repo PR that Loom opens, and merges when the
  component says `slicing = auto` and the decider approves.

**There is no decider in production yet** (decision 0043). P05 builds the `Decider` interface and
everything around it; P11 implements it. Without one, `loom serve` exits at start and says why
(R-b). The **stand-in** of TU-05 exists only in tests, behind the same interface, and is never in
the shipped binary.

## 2. Acceptance criteria (verbatim from the umbrella)

**TU-05 One story, unattended**
In P05's tests, a stand-in decider runs these (Loom has no stand-in in production; it starts no
worker until P11 brings the real decider, decision 0043): it approves a design and plan when their
builder check reports nothing important, and approves a slicing PR when `loom plan check` passes. It
answers every question with "decide by the directives and record your assumption in the design",
so a story can pass refinement without input.
- TU-05.1 With a sandbox planning repo and a sandbox component repo, a `ready` story with no
  dependencies goes through refinement and implementation and becomes a PR, without any input.
- TU-05.2 The PR's title, body and commits meet R8, and its tests carry the story's AC tags.
- TU-05.3 A worker's question reaches the `ask_decider` tool and gets the stand-in's answer.
  Every assumption it led to is listed in the design.
- TU-05.4 A failed run retries once from a clean worktree, then goes to `blocked` with its
  cause.
- TU-05.5 The implementer is a separate run. Its context contains none of the refinement run's
  messages, only the files of §4 (verified from the run records).
- TU-05.6 An epic without stories is sliced into a planning-repo PR. With `slicing = auto` Loom's
  service merges it once the decider approves. With `review` it waits for Jann.

**Reading of the criteria** (decided with Jann or forced by the facts; never a change to them):
- *"In P05's tests, a stand-in decider runs these"*: every TU-05 criterion is proven with the
  stand-in plugged into the `Decider` interface; production has no decider until P11 (decision
  0043). The preamble says so since umbrella version 11.
- *"their builder check"*: the refiner's builder check, the fresh subagent of brainstorming that
  reads the design (umbrella §4). The kit's `pre-tool-use` hook classifies it (P04's dispatch log)
  and P05 records its answer (R-k). The test stand-in approves a document when the latest builder
  check of that run reported "nothing important left"; writing-plans has no builder check, so the
  stand-in approves a plan when the design was approved. Real plan review is TU-11.5.
- *"Every assumption it led to is listed in the design"*: generalised (decision 0046) to every
  design: a section **Decisions during refinement** lists one entry per answered question. With the
  stand-in, those entries are the assumptions.
- *"a sandbox planning repo and a sandbox component repo"*: two private repos on GitHub for the
  live test, created by Jann's OK in the implementation (decision 0044); CI uses local copies of
  the same fixtures with a fake GitHub.
- *"its context contains … only the files of §4"*: the implementer's prompt, brief and mounts are
  stored with its run record; the test compares them, and its raw stream, with the refiner run's.

## 3. Scope

**In:**
- `loom serve`: the server process, its config file, and the tasks it runs: the planning poller,
  the reconciler, the decider socket, P02's state sync and P06's audit task.
- The reconciler and its steps (§5.3), including `ready` backlog stories without an epic
  (decision 0045) and dependency gating through `loom-plan`'s graph.
- The `Decider` interface and the `ask_decider` path: socket server in Loom, stdio MCP shim
  `loom kit decider` in the container.
- Run records, run events and decider calls in PostgreSQL (decision 0029); `RunLookup` for P06.
- The run driver: brief, planning copy, `RunSpec`, start, event capture, verdict, retry.
- The slicing PR: from the slicer's output to a planning-repo PR; merge under `slicing = auto`.
- PR facts through `gh`: open, view, close, merge (T5).
- The first worker image (`images/worker/Containerfile`), to P03's image contract (R-n there).
- Kit changes in the fork, as kit **1.1.0** (a fork PR that waits for Jann, decision 0030): the
  refiner's Decisions section; the implementer's PR body trailers.
- `loom-core::kit::Brief` format 2: the run id and the planning copy's path.
- `loom-plan`: what a planning copy holds per role; backlog stories in the index and the brief.
- `loom-store`: backlog stories (`epic: None`) in moves and the mirror.
- Tests for every TU-05 AC; a live test (ignored) against the two GitHub sandbox repos.
- **The protected PR** (its own, waits for Jann): decisions 0043–0046, the umbrella edits (TU-05's
  preamble; §9 build order and stages; §10 O0 and the onboarding line; §11 the install and
  self-update entry), and `CLAUDE.md`'s stage order.

**Out:** the real decider, intake judgement, returns and escalations to Jann (P10–P12); the
scheduling policy beyond one global cap and dependency gating (P08: budgets, fair share, overlap,
stuck detection, resuming after rate limits); the merge pipeline, `loom-review`, auto-merge and
the `merged` move after review (P07, except PR state polling, R-p); cockpit and API (P13, P14);
Jann's pause and re-run commands (P16); deployment and the compose file (P19); the daily price
refresh and stream pruning job (P19, the service's schedule).

**Order.**
1. The protected PR (decisions and umbrella edits) and this spec's PR go up together; both wait for
   Jann.
2. P06 (#41) merges before P05's implementation starts: P05 builds on `RunLookup` with decision
   0042's `RunRecord { story, runs }`, on `may_start`, `ComponentStore`, `audit_task`, and on P06's
   R4 and R8 rules (R-m). P05 doesn't copy or fake P06's types.
3. The fork PR (kit 1.1.0) waits for Jann; P05's implementation PR pins the fork branch until the
   tag exists, then `kit-v1.1.0` (P04's pattern).

## 4. Decisions

### 4.1 Decided by Jann (refinement, 3 Dec 2026)

| # | Decision | Record |
|---|---|---|
| D1 | **No stand-in in production.** Loom never goes live without a decider. P05 ships the `Decider` interface; with none configured the server starts no worker. The stand-in exists only in tests. | 0043 |
| D2 | **Loom v1.0.0 is all 20 phases.** The editor is onboarded only after v1.0.0, with full functionality and no shortcuts. Once P05–P08 and P10–P12 have merged, Loom builds its own remaining phases (P09, P13–P20) as its first component. | 0043 |
| D3 | **The live test uses two private sandbox repos on GitHub** (planning and component), which later phases and end-to-end tests reuse. | 0044 |
| D4 | **P05 runs `ready` backlog stories**, without an epic, so compliance stories (P06) can clear a drift pause. | 0045 |
| D5 | **A reconciler drives the loop.** Each pass computes the next step of every item from git and PostgreSQL, as Rust `match`es over the states. P08 adds the scheduling policy over its candidates; there is no job queue. | 0046 |
| D7 | **Every worker uses what exists** (plan change allowed by Jann, 9 Dec 2026). The refiner researches before it designs; its design has a section `## What exists` naming, for each part, what it uses, with sources, or why custom work is needed; the refiner check fails without it. The implementer asks the decider before building its own version of something the plan didn't foresee. Kit 1.2.0 carries the text (1.1.0 was already merged and tagged; Jann, 9 Dec 2026). | 0048 |
| D6 | **Every design lists its decisions.** A section *Decisions during refinement* holds one entry per answered question; `loom kit check` enforces it. TU-05.3's assumptions are this rule with the stand-in. | 0046 |

Answered in P06's final review (from this refinement's questions): R8 accepts every run of a
story, `RunRecord { story, runs: Vec<RunId> }` with typed ids (decision 0042); merge commits are
skipped (0041).

### 4.2 Claude's calls (Rulings, for Jann to check)

- **R-a `ask_decider` over a mounted Unix socket.** Each run gets a socket at
  `<data_dir>/runs/<id>/decider.sock`, mounted at `/loom/decider.sock`. In the container the CLI
  starts `loom kit decider` (stdio MCP server, `rmcp`, server name `loom`, tool `ask_decider`,
  P04's R-h shapes), which forwards each call as one JSON line and waits for the reply. Loom knows
  the run from the socket, never from the worker's word. — The network path would need a hole in
  T4's LAN block. — Cost if wrong: one transport module. The socket code is `cfg(unix)`; its tests
  run on Linux (like P03's container code, decision 0011).
- **R-b The `Decider` interface** (`loom-core::decider`, async trait): `answer(ask, ctx)`,
  `approve(ask, ctx)` (design or plan), `review_slicing(pr, ctx)`, `intake_epic(epic, ctx)`,
  `intake_story(story, ctx)` (backlog stories). Each returns P04's `DeciderReply` or a typed
  verdict (`Accepted`, `AcceptedWithNotes`, `Questions`, `Escalated`). `ctx` names the project, the
  item and the run. P11 implements it. The server's config must name the decider (a required
  key); P05 knows no kind, so every value is refused and `loom serve` exits at start with "no
  decider configured: Loom starts no worker without one (P11)". No part of the server runs without
  it, so nothing is polled or marked as seen before a decider exists. Tests build the server's
  parts directly with the test stand-in. — No half-running server (decision 0043). — Cost if
  wrong: one trait.
- **R-c The reconciler is one function of facts → steps.** `next_steps(facts) -> Vec<Step>` in
  `loom-core::reconcile` is pure: no I/O, a `match` per item state. The `loom` crate gathers the
  facts (planning repo, current states, runs, open PRs, component status) and executes each step
  in its own module (`step/<name>.rs`, one line in the dispatch). It runs on every poll, when a run
  ends, and when a decider reply arrives. — Directive 1; P08 slots in as the filter over the
  steps. — Cost: none.
- **R-d Start policy in P05**: a global `max_runs` (default 1) and dependency gating with
  `loom_plan::graph::DependencyGraph::waits_for` (a story starts only when all its `after` and
  `needs` are `merged`), plus P06's `may_start` with `RunPurpose::Compliance` for
  `origin: compliance` stories and `Other` for everything else, the slicer included. Running runs of
  a component paused meanwhile finish; the next run asks again. — P08 widens this policy; nothing
  here is thrown away. — Cost: none.
- **R-e What a failed run is.** (Replaced by §11.4 and §11.6, decision 0060.) A run fails when it ends with any cause other than `Completed`, or
  when `loom kit check` (Loom's verdict, P04 R-j) fails. It does **not** fail, and uses no retry, when
  it ends `RateLimited` (no new run starts before `resets_at`), `AuthFailed` (no new run starts at
  all; the error is logged until the token is fixed and the server restarted), or when Loom itself
  stopped or crashed under it (the reconciler finds a record without an end and starts the step
  again, T6). An `escalated` reply ends a refiner run with its checkpoint (P04's rules) and moves the
  story to `blocked` with the escalation as its cause; that's not a failure either (P12 resumes it).
  — TU-05.4 is about the story's own failures; usage limits and Loom's restarts aren't. — Cost if
  wrong: one arm of a `match`.
- **R-f Retry from a clean worktree.** The second attempt is a new run in a new clone (P03 makes a
  clone per run). A refiner's work is pushed only after it passes (R-g), so a failed refiner left
  nothing on the remote. Before an implementer's retry Loom closes the attempt's open PR, if any,
  with a comment naming the run, and resets the story branch to the refined commit with
  `git push --force-with-lease=<branch>:<sha it last saw>`. The story branch is written only by Loom's
  runs of that story, one at a time; no person and no other run shares it. Attempts are counted per
  step: the refiner and the implementer each get one retry, and a resumed refiner after an
  escalation (P12) starts a new count. After a step's second failure the story goes to `blocked`
  with `Cause::Blocked { run, note }` naming both runs and their causes. A slicer is retried the
  same way; after its second failure the epic is `blocked`.
  — Cost if wrong: a closed PR more on GitHub.
- **R-g Loom pushes the refiner's branch.** The refiner commits; after its check passes Loom pushes
  the story branch from the run's clone and records the refined commit. The implementer's clone
  starts from it. A refiner that ended on an `escalated` reply is pushed too, as its checkpoint
  (umbrella §3.1 step 6), so P12's resumed run starts from it; a failed refiner is not. — Only
  checked work and checkpoints reach the remote. — Cost: none.
- **R-h Run records** (`loom-store`, migration `0004_runs.sql` or the next free number):
  `runs` (id, project, component, item kind and key, role, attempt, started and ended at, stop cause,
  verdict report, kit ref and manifest version, CLI version, image id, branch, base and head commit,
  inputs: prompt, brief, mounts with content hashes), `run_events` (run id, seq, time, typed event as
  `jsonb`), `decider_calls` (run id, seq, ask, reply, time) and `story_prs` (repo, number, story,
  opened by run, state). Runtime `sqlx` queries (P03 R-i). `RunLookup::run_for_pr` returns the story
  of the PR and every run of that story since its last restart from `queued` (decision 0042). —
  Cost if wrong: a migration.
- **R-i The planning copy.** Workers never hold a planning-repo token (umbrella §3.2). Loom copies
  the files a role may read from its own planning clone into `<data_dir>/runs/<id>/plan`, mounted
  read-only at `/plan`: the refiner gets the story (and its plan file, if any), its epic, the
  project and component directives, the vision and `canon/`; the implementer gets the story and the
  directives only (umbrella §3.1 step 7); the slicer gets a writable copy of the whole planning repo
  (its output folder, P04 R-m), provisioned with `loom kit provision`. The selection is one function
  in `loom-plan::copy`. — One place decides what a role sees (directive 1). — Cost if wrong: a file
  more or less in one list.
- **R-j Brief format 2.** `Brief` gains `run_id`, `story_runs` (every run of the story since its
  last restart from `queued`, this one included; what `RunLookup` returns) and `plan_root`
  (`/plan`); `story.file` stays relative to it. `BRIEF_FORMAT` becomes 2; the hooks read both fields. The image's `loom` is the
  server's own build, so hook and server always agree on the format. — Cost: none.
- **R-k Builder-check answers are recorded.** The kit's `pre-tool-use` hook already logs subagent
  starts (P04 R-u). P05 adds the template `builder-check` (brainstorming's
  `builder-check-prompt.md`, by its opening phrase, decision 0039) and a `post-tool-use` hook entry
  that appends the subagent's final answer for a `builder-check` start to `.git/loom/dispatches.jsonl`.
  The socket server reads it from the run's clone when an approval comes. Production's decider (P11)
  may use it; the test stand-in does. — Facts a hook recorded, not the model's word. — Cost: one
  hook event in the fork and one template marker.
- **R-l Decisions during refinement.** The shim also appends each call and reply to
  `.git/loom/ask-decider.jsonl` (never committed), so the stop hook can count them. `loom kit check
  --role refiner` fails when the design has no heading `## Decisions during refinement`, or when that
  section has fewer list entries than `answered` questions. Loom's own verdict passes the count from
  `decider_calls` (`--answered <n>`), not from the file. — The count, not the wording: the gate
  isn't a fortress (directive 4); P07's reviewer reads the entries. — Cost if wrong: a matching
  rule.
- **R-m R8 and AC tags, enforced before the PR is trusted.** A `commit-msg` hook that Loom writes
  into each run's clone appends `Loom-Story: <key>` and `Loom-Run: <run id>` with
  `git interpret-trailers --if-exists addIfDifferent` (enforced in code, directive 6). The implementer
  check adds: the PR title and every commit of the branch pass P06's R8 rule against the run record,
  the PR body carries both trailers, and P06's R4 rule finds a tag for every criterion of the brief.
  The check calls P06's rule functions (one source of each rule) with a run record built from the
  brief's `story_runs`, so the stop hook inside the container checks R8 the same way as Loom's
  verdict. `loom-gate` depends on `loom-run`, so this combined check lives in the `loom` crate
  (`loom::verdict`), which `loom kit hook` and `loom kit check` already belong to; `loom-run::check`
  keeps P04's parts. — Cost: none.
- **R-n Loom completes the PR body.** After the implementer's check passes, Loom appends a "Loom"
  section to the PR body with `gh pr edit`: the story and its runs, the kit version, the dispatch
  counts (P04 R-u) and the decisions made during refinement and implementation. — Facts from Loom's
  records for P07's reviewer and for Jann. — Cost: one `gh` call.
- **R-o The slicing PR.** For an epic in `slicing`: a slicer run whose work tree is P03's clone of
  the **planning repo** (its `repo_url`), on the branch `loom/slice-<epic key>`, at `/work`; the
  brief's `output_dir` is `/work`, provisioned with `loom kit provision`. The worker has no
  planning token and never pushes. After it passes, Loom runs `loom kit keys` and `loom plan check`
  on the clone, commits what the stop hook left uncommitted (Conventional Commits, `Loom-Run`
  trailer, under Jann's identity as every Loom write is), checks that only the epic's `tickets/`
  folder changed, pushes the branch with the planning token and opens the PR with `gh pr create`. Then `Decider::review_slicing`. With
  `slicing = auto` and an approval, Loom merges it (`gh pr merge --squash`); with `review` it waits
  for Jann's merge. The poller sees the stories on the default branch; a merge commit recorded as
  Loom's own slicing merge moves the epic to `active` with `Cause::SlicingMerged` and triggers no
  new intake (umbrella §3.1 step 4). A slicing PR the decider returns is closed and the epic is
  sliced again, at most twice more, then it is `blocked`. — Cost if wrong: one step module.
- **R-p PR state polling.** For stories `in-review`, the reconciler reads the PR's state with
  `gh pr view`; a merged PR moves the story to `merged` (`Cause::PrMerged`), and an epic whose
  stories have all merged to `done`. A PR closed without merging moves the story to `blocked`. P07
  takes over the merge itself and reuses this. — Dependent stories need `merged` to start (R-d). —
  Cost: one step module.
- **R-q Detecting Jann's changes.** The poller fetches the planning repo every `poll_interval`
  (default 60 s) into its own clone (P02 R-o: the state sync's clone stays its own), reads it with
  `loom_plan::read`, and compares each item's file blob with the last one it saw (`seen_items`
  table). A new `ready` epic or backlog story enters intake; a changed `ready` epic goes back to
  `intake` (decision 0027) unless the change is Loom's own slicing merge; `loom: paused` and
  `status: dropped` items get no new run (running ones finish). An epic's content, for this
  comparison, is its file, its `tickets.toml` and the set of its story files, so a story Jann adds
  to an `active` epic, or removes, sends the epic back to `intake`, and its intake reviews the new
  story. After a re-intake is accepted, only stories without a state are queued; stories already
  in the loop keep their state (P16 brings re-runs). A story file edited after it was queued is
  taken as it is when its refiner starts. — Cost: none.
- **R-r Configuration**: one TOML file, `loom serve --config <path>`. It holds the project's
  planning repo (URL, branch), `data_dir`, `poll_interval`, `max_runs`, caps per role, the
  `RunConfig` of P03, P06's `AuditConfig` and `GateConfig` values, the decider (R-b), and the
  **names** of the environment variables for the database URL, the Claude token, the worker's GitHub
  token and the planning token. Values of secrets are never in the file (T8). Parsed with `serde`
  and `toml`, unknown keys are errors. — P06 R-v leaves this file to P05. — Cost: none.
- **R-s The server needs the GitHub App.** `loom serve` starts P06's audit task, which reads branch
  protection through the App; without the App's id and key it stops with a clear error. — No
  part of the system is optional in production (decision 0043). — Cost if wrong: an `Option` and a
  log line.
- **R-t The worker image** (`images/worker/Containerfile`): Debian slim pinned by digest (P03's test
  base), a non-root user with the host uid (P03 R-n), `git`, `gh`, `uv`, `curl`, `rustup` (no
  toolchain baked in: a repo's `rust-toolchain.toml` installs its own through the proxy), the Claude
  CLI from its native installer, and the `loom` binary of the same build copied in. Built with
  `podman build`, the command in `crates/loom/README.md`. Node and pnpm wait until a component needs
  them (Loom's own `web/`, when Loom builds itself). — Rust is what Loom itself needs next; the
  sandbox component is a tiny Rust crate. — Cost if wrong: a line in the Containerfile.
- **R-v Approvals are a gate.** The refiner's verdict also requires, in `decider_calls`, an
  `approved` reply for the design and one for the plan, each given after the document's last
  change in the run (the call's `document` path and the commit that changed it). A refiner that
  skipped an approval, or stopped after `returned`, fails its check. The cap of 3 rounds is the
  decider's (TU-11.5); the socket server only records. — Directive 6. — Cost: none.
- **R-w A backlog story whose intake isn't accepted** moves `queued` → `blocked` with the decider's
  questions or escalation as its cause (a story has no state before `queued`). — Cost: none.
- **R-u The live test** (`crates/loom/tests/loop_live.rs`), ignored with
  `#[ignore = "needs a Claude login, Podman, network and the GitHub sandbox repos; spends usage; run by hand (decision 0044)"]`:
  it restores both sandbox repos to the fixtures in `crates/loom/tests/fixtures/sandbox/` with a
  new commit on their default branches (no force push), closes leftover PRs and deletes leftover
  story branches, then runs the server's reconciler in-process with the test stand-in until the
  story's PR exists and the auto-sliced epic is `active`. Its asserts are TU-05.1–05.6's, on real
  GitHub. — Cost: test code only.

## 5. Design

### 5.1 Crates and modules

One job per module (directive 1); each names its tool or crate (directive 2).

| Crate · module | Job | Tool or crate |
|---|---|---|
| `loom-core::decider` | `Decider` trait, `DeciderContext`, `IntakeVerdict`, `SlicingVerdict` (R-b) | `async-trait` style boxed futures as P06's ports |
| `loom-core::reconcile` | `Facts`, `Step`, `next_steps` (R-c), the failure rules (R-e) | – |
| `loom-core::kit` | `Brief` format 2 (R-j); the `builder-check` template id | `serde`, `schemars` |
| `loom-plan::copy` | which planning files a role sees (R-i) | `std::fs` |
| `loom-plan` index, brief | backlog stories (no epic) in the index and in `brief::for_story` | – |
| `loom-store::runs` | `runs`, `run_events`, `decider_calls`, `story_prs`; `RunLookup` impl (R-h) | `sqlx` runtime queries |
| `loom-store::seen` | `seen_items` (R-q) | `sqlx` |
| `loom-store::state` | moves and mirror rows for stories with `epic: None` (D4) | – |
| `loom-run::check` | refiner: Decisions section (R-l) | `git` |
| `loom` `verdict` | the combined checks: P04's role checks plus R8, R4 and body trailers (R-m), approvals (R-v) | `loom-run::check`, P06's rules, `gh` |
| `loom-run::hook` | `post-tool-use` for builder-check answers (R-k) | `serde_json` |
| `loom-run::dispatch` | the `builder-check` template marker | – |
| `loom-run::clone_hooks` | writes the `commit-msg` hook into a run's clone (R-m) | `git interpret-trailers` |
| `loom` `serve` | the server: config, tasks, shutdown | `tokio`, `clap` |
| `loom` `config` | the TOML config (R-r) | `serde`, `toml` |
| `loom` `poll` | planning clone, fetch, read, compare (R-q) | `git` CLI, `loom-plan` |
| `loom` `facts` | gathers `Facts` for the reconciler | – |
| `loom` `step/*` | one module per step: `intake`, `slice`, `slicing_pr`, `refine`, `implement`, `retry`, `block`, `pr_state` | – |
| `loom` `driver` | one run: planning copy, brief, `RunSpec`, socket, start, events to the store, verdict | `loom-run` |
| `loom` `decider_socket` | the per-run socket server: reads a line, calls the `Decider`, records the call, replies (R-a) | `tokio::net::UnixListener` |
| `loom` `kit_cmd` | + `loom kit decider` (stdio MCP shim, R-a) | `rmcp` (moves from a dev-dependency to a dependency) |
| `loom` `github` | `gh pr create`, `view`, `edit`, `close`, `merge` with a token from the environment | `gh` CLI (T5) |
| `images/worker` | the worker image (R-t) | Podman |

A new step is one module plus one line in the step dispatch; a new fact is one field of `Facts`.

### 5.2 The kit (fork, kit 1.1.0)

A fork PR on `FPGSchiba/bmad-method`, waiting for Jann (decision 0030):
- `overlay/refiner.md`: write the section `## Decisions during refinement` in the design, one list
  entry per answer: the question, the answer, and what the design does because of it.
- `overlay/refiner.md`: research what exists (standards, tools, libraries, state of the art) before
  designing; the design's section `## What exists` names, for each part, what it uses, with sources,
  or why custom work is needed (D7).
- `overlay/implementer.md`: before building its own version of something the plan didn't foresee,
  ask the decider (D7).
- `overlay/implementer.md`: the PR body ends with `Loom-Story: <key>` and `Loom-Run: <run id>` from
  the brief; commit trailers are added by Loom's hook.
- `hooks/hooks.json`: `PostToolUse` for `Agent|Task` → the shim (R-k).
- The manifest's version `1.1.0`, the README's change list; tag `kit-v1.1.0` after the merge.

### 5.3 The steps

Facts per pass: the planning repo as read now; every item's current state (P02); open and ended
runs; open PRs and their states; component statuses (P06); `seen_items`.

| Item and state | Condition | Step |
|---|---|---|
| epic, new `ready` / changed | – | `intake`: `Decider::intake_epic`; accepted → `slicing` (no stories) or `active` (stories queued); questions → `blocked` |
| epic `slicing` | no slicer run | `slice` (slicer run) |
| epic `slicing` | slicer passed | `slicing_pr` (open, review, merge if `auto`) |
| epic `slicing` | PR merged | → `active`, its stories `queued` |
| backlog story, new `ready` | – | `intake`: `Decider::intake_story`; accepted → `queued`, else `queued` → `blocked` (R-w) |
| story `queued` | dependencies merged, `may_start`, under `max_runs` | `refine` (→ `refining`) |
| story `refining` | refiner passed (check and approvals, R-v) | push (R-g) → `refined` |
| story `refining` | refiner escalated | push the checkpoint (R-g) → `blocked` |
| story `refined` | `may_start`, under `max_runs` | `implement` (→ `implementing`) |
| story `implementing` | implementer passed | PR body (R-n) → `in-review` |
| story `refining`/`implementing` | run failed, first time | `retry` (R-f) |
| story `refining`/`implementing` | the step's run failed again | `block` |
| story `in-review` | PR merged / closed | `pr_state` (R-p) |
| epic `active` | all stories merged | → `done` |

Every move goes through `StateStore::apply` with an idempotency key built from the item, the
target and the run (P02's contract), so a step executed twice after a crash moves once.

### 5.4 One story, step by step

1. `refine`: the driver copies the refiner's planning files (R-i), builds the brief
   (`loom_plan::brief::for_story`, format 2), opens the run's socket, writes the clone's
   `commit-msg` hook, and starts the run with `LOOM_ROLE=refiner`, `LOOM_BRIEF`, the mounts,
   `--disallowedTools` (`WORKER_DISALLOWED_TOOLS`) and `--mcp-config` naming `loom kit decider`.
   Caps come from the config's refiner caps.
2. Events stream into `run_events` and P03's raw stream store; decider calls into `decider_calls`.
3. The run ends; the driver computes the verdict (`loom::verdict`: the refiner check with
   `--answered <n>` from `decider_calls`, and the approvals of R-v) on the clone and stores it. Passed → push (R-g) → `refined`.
4. `implement`: a new run with the implementer's planning files, a new clone of the pushed branch,
   and nothing of the refiner's run: no messages, no session id, no prompt of it (TU-05.5). Its
   prompt names the role and the story key only.
5. Verdict passed (clean tree, pushed branch, open PR, R8, R4, trailers) → `story_prs` row, PR body
   (R-n) → `in-review`.

### 5.5 Tests and CI

- **The reconciler** (`loom-core`): unit tests of `next_steps` for every row of §5.3 and every arm
  of R-e, on every platform.
- **The loop without a model** (`crates/loom/tests/`, Linux, CI): the server's reconciler and driver
  with the local launcher (P03 R-p), a scripted fake `claude` (a Rust test binary that acts as the
  refiner or implementer: writes the design and plan, calls `ask_decider` through the real shim and
  socket as an MCP client, commits, "opens a PR"), local bare remotes made from the sandbox
  fixtures, a fake `gh`, a throwaway PostgreSQL (T4b), and the **test stand-in** (`tests/support/`),
  never compiled into `loom`.
- **The live test** (R-u), run by Jann.
- Every test that proves an AC carries `// AC: TU-05.n`. `loom`'s coverage meets the 80 % floor in
  CI.

## 6. How each AC is proven

| AC | Proof |
|---|---|
| TU-05.1 | Fake loop: a `ready` story without dependencies in the sandbox planning fixture goes `queued → refining → refined → implementing → in-review` with no input, two runs recorded, a PR recorded in `story_prs` and present in the fake `gh`. Live: the same against the GitHub sandbox, the PR exists on GitHub. Without a decider in the config, `loom serve` starts no run and says why. |
| TU-05.2 | The PR's title, body and commits pass P06's R8 rule with the run record (fake and live); P06's R4 rule finds every criterion's tag in the PR's tests; a commit made without trailers in a run's clone gets them from the hook. |
| TU-05.3 | The fake refiner's question reaches the socket through `loom kit decider` and gets the stand-in's answer (`decided_by: stand-in`), recorded in `decider_calls`; the design's *Decisions during refinement* has an entry for it; `loom kit check --role refiner` fails a design with fewer entries than answered questions, and passes with them. |
| TU-05.4 | A refiner that fails once is retried in a new clone and passes; one that fails twice moves the story to `blocked` with a cause naming both runs; an implementer retry starts at the refined commit with the failed attempt's PR closed; a story whose refiner needed its retry still gets one implementer retry; `RateLimited`, `AuthFailed` and a Loom restart use no retry (R-e). |
| TU-05.5 | From the run records: the two runs differ; the implementer's stored prompt, brief and mounts contain none of the refiner's assistant messages, session id or prompt; its mounts are the story and the directives only; its raw stream holds none of the refiner's message ids. |
| TU-05.6 | An epic without stories: a slicer run, keys assigned, `loom plan check` clean, a branch and PR in the planning remote; `slicing = auto` and approval → merged by Loom and the epic `active` with no new intake; `review` → the PR stays open and the epic stays `slicing` until the fake remote shows Jann's merge. |

## 7. Interfaces other phases use

- `loom_core::decider::Decider`: P11 implements it; P12 handles `Escalated`.
- `loom_core::reconcile::{Facts, Step, next_steps}`: P08 filters the steps (budget, limits, overlap,
  stuck detection); P16 adds steps for Jann's commands.
- `loom_store::runs`: P06's `RunLookup`; P13's stream of run events; P17's spend; P20's activity tab.
- `loom::step::pr_state`: P07's merge pipeline.
- `images/worker`: P19 ships it.
- The GitHub sandbox repos and their fixtures: P07's and later end-to-end tests.

## 8. Risks

1. **Unix sockets in rootless Podman** with `--userns=keep-id`: the socket is created by the server's
   user and mounted; the container user has the same uid, so it can connect. The plan's first task
   proves it in a container test before anything builds on it.
2. **`post-tool-use` output of a subagent** may not carry its final answer in a stable field. The plan
   checks the hooks documentation and a recorded fixture first; if it doesn't, the builder-check
   answer is read from the stream's `tool_result` of that `Agent` call instead (the run's events, also
   facts, not the model's word).
3. **Two repos and two waits**: the fork PR and the protected PR wait for Jann; P06 must merge first.
   The plan orders the work so nothing waits idle.
4. **Force-with-lease on the story branch** (R-f): if anything else ever wrote to a story branch,
   the lease fails and the story is `blocked` with that reason, never overwritten.
5. **The size of the phase.** It is the largest so far. The plan splits it into independent tasks
   along the modules of §5.1; the reconciler's pure core comes first.

## 9. Left to the builder

Exact type, field and module names; the prompt texts of each role (short: the role and the story
key, the kit carries the rules); the JSON line format on the socket; index choices; the fake
`claude`'s script format; the sandbox fixtures' contents beyond one ready story without
dependencies, one ready epic without stories (`slicing = auto`) and one with `slicing = review`; how
the planning clone is locked against concurrent fetches; the log lines.

## 10. Addendum: the worker's clone is data only (decision 0058)

Status: approved by Jann (refine step of the addendum, 23 Dec 2026). Surfaced by the final
review's round 1, which found six ways a worker reaches the host through its clone. The ACs are
unchanged. This section changes how R-a (the approval head), R-g (the refiner's push), R-m (the
verdict's R4/R8), R-o (the slicer's finish) and R-v (approvals) are built. Where it and §4–§5
disagree, this section wins.

### 10.1 The rule

**Once a worker's container has started, Loom never runs `git` or `gh` on that clone on the host,
and never reads a file from it.** Everything Loom needs from a run reaches it as data, made inside a
sandbox and read as untrusted.

Already built in round 1, not redone here:
- `gh` always runs with `--repo`, in Loom's own folder, with a cleared environment, and with the
  planning token for the planning repo;
- the untrusted-file reader `loom_run::jsonl` (regular files only, `O_NOFOLLOW`, 16 MiB).

Before the worker starts, the clone is still Loom's own: P03 clones it, P05 provisions the slicer's
copy, writes the `commit-msg` hook and reads the base commit. That stays as it is, with plain
`loom_run::git`.

### 10.2 The capture

When the worker's container has stopped, the driver runs a **capture container**:

- **Sandbox:**
  - the worker image, with `--network none`;
  - **no environment** passed: no credential, no proxy;
  - no `/kit`;
  - `--userns=keep-id` as the worker, a `--read-only` root;
  - `--pids-limit` and `--memory` caps, and a wall-time cap (default 120 s, `[capture] timeout`).
- **Mounts:** the clone at `/work`, read-write, because git writes the snapshot's objects there.
  The only other mount is a fresh, empty **capture folder** `<data_dir>/captures/<run id>/`, at
  `/out`.
- **Command:** `loom kit capture --out /out --base <base commit> --branch <story branch>`. The
  image's `loom` is the server's own build. The capture fails unless the clone's `HEAD` is the story
  branch (`--branch`), so every check, push and rule judges the same commit. It runs git **inside the sandbox**, where the worker's
  configuration may do what it likes, but only to itself.

`loom kit capture` writes:

| File | Content |
|---|---|
| `run.bundle` | `git bundle create` of `refs/loom/head` (the clone's `HEAD`) and `refs/loom/snapshot`, with the base commit as prerequisite (`<base>..`) |
| `refs/loom/snapshot` (in the bundle) | a commit whose parent is `HEAD` and whose tree is the work tree as `git add -A` sees it. It is built with a temporary index (`GIT_INDEX_FILE`), so uncommitted and untracked files are in it and the clone's index is untouched |
| `logs/<name>.jsonl` | copies of `.git/loom/{dispatches,skills,ask-decider}.jsonl`: regular files only, each cut at 16 MiB |
| `capture.json` | format 1, the run id, the base, head and snapshot shas, and which logs were cut or absent |

The capture is not trusted output. Loom reads it like any other file a worker can influence:
- `capture.json` and `logs/` with `loom_run::jsonl`'s rules: regular files, no links followed,
  size caps;
- the bundle is capped at `[capture] max_bundle_bytes` (default 1 GiB);
- every sha the capture names is checked against the repository Loom fetched it into (§10.3).

A capture that times out, fails, or leaves a missing or invalid file makes the run **failed**, with
the cause `capture: <what>`. Under R-e it counts as an attempt: a worker that breaks its clone
breaks its own run. (§11.4: only when the worker's clone caused it.)

After the capture, the run directory is removed: P03's `keep_run_dirs` decides again, and the
driver no longer forces it on. The capture folder lives until the run's finish step is done.

### 10.3 Loom's own repository

For each repository (a component, or the planning repo), Loom keeps a bare **inspection repository**
at `<data_dir>/inspect/<owner>/<name>.git`. Only Loom makes and configures it:
- `transfer.fsckObjects`, `fetch.fsckObjects` and `receive.fsckObjects` on;
- `core.hooksPath`, `core.fsmonitor` and attributes off;
- no filters and no alternates.

Each use goes in this order:
1. It fetches the repository's P03 mirror (`refs/heads/*:refs/remotes/origin/*`), so the bundle's
   prerequisite is present.
2. It fetches the bundle (`refs/loom/*:refs/runs/<run id>/*`), with fsck.

Every host-side check reads only this repository, and only these refs.

The mirror itself is not used for this, because its `+refs/*:refs/*` fetch with prune would delete
`refs/runs/*`. P06's `Checkout` (`loom-gate::repo`) already reads a bare repository by revs, and
the verdict uses it on the inspection repository.

### 10.4 Where each host-side git goes

| Today (on the worker's clone) | After |
|---|---|
| `driver/mod.rs`: `rev-parse HEAD` at the run's end | `capture.json`'s head, checked against `refs/runs/<id>/head` |
| `decider_socket.rs`: `head_of`, live, per call | gone: an approval is bound to the document's bytes (§10.5) |
| `verdict/approvals.rs`: `changed_since` (`log head..HEAD -- doc`) | the sha-256 of the document in the snapshot equals the approved hash |
| `verdict/rules.rs`: `Checkout::at(work)`, plain git, unfiltered (R4, R8) | `Checkout::at(inspection repo)`, with `refs/runs/<id>/head` and `refs/runs/<id>/base`: the default branch as GitHub has it, fetched into the run's own ref at verdict time (`refs/remotes/origin/*` is as old as the run's start, and another run's fetch may move it) |
| Role checks (`check/{refiner,implementer,slicer}.rs`): `status --porcelain`, `log -1 -- <doc>`, `rev-parse @{u}` | **Clean:** head and snapshot have equal trees. **Committed:** a document's blob is the same at head and in the snapshot. **Pushed:** `Remote::tip(branch)` on GitHub equals head (`ls-remote` by Loom, not the clone's tracking ref) |
| Slicer: new story paths (`diff --diff-filter=A`, `ls-files --others`) | the diff of base and snapshot in the inspection repository |
| The refiner's and implementer's documents, read with `fs::read_to_string` | blobs read from the inspection repository (`cat-file`), capped |
| `dispatch::read` and `loom_section`'s dispatch counts, from `.git/loom/` | the capture's `logs/dispatches.jsonl`, read with `loom_run::jsonl` |
| `step/finish_slicer.rs`: `keys::assign` and a commit in the clone, `diff`, `rev-parse` | the snapshot is exported into a Loom scratch folder by P06's `export_tree` (which refuses escaping paths); `keys::assign` and `loom plan check` run there; the commit is made in the inspection repository from that export, with a temporary index (`git add -A -- <epic>/tickets`, `write-tree`, `commit-tree -p head`), under Jann's identity with the `Loom-Run` trailer; only the epic's `tickets/` may differ from the base |
| `step/remote.rs`: `fetch_from(work)`, then a push (refiner, checkpoint, slicer) | `git push` from the inspection repository: `refs/runs/<id>/head:refs/heads/<branch>` (for the slicer, the commit above) |
| `finish_refiner.rs` / `finish_slicer.rs`: `work_dir.is_dir()` | the capture folder and its refs exist; absent → interrupted, as before |

### 10.5 Approvals bound to content

- **The shim sends the document.** On each `kind: approval` call, `loom kit decider` (the shim
  inside the container) sends the document's bytes, capped at 1 MiB (a bigger or missing document
  gets an error reply). It also sends the latest builder-check answer from the dispatch log, if
  there is one. These extra fields are the shim's, on the socket line; the model's `ask_decider`
  input doesn't change.
- **Loom hashes what it receives.** The socket server hashes the bytes itself (sha-256), stores
  the hash and the bytes in `decider_calls`, and passes the bytes to `Decider::approve`. A decider
  judges exactly what it approved.
- **A decider never gets a clone path.** `DeciderContext.work` goes. The test stand-in reads the
  builder-check answer from the call.
- **The evidence changes.** `Evidence.approvals` become `{ document, sha256 }`. R-v now reads: the
  design and the plan in the snapshot hash to an approved hash. "After the document's last change"
  follows from that.

### 10.6 One check, two places

The role checks still run inside the container too, as the stop hook's nudge and as `loom kit
check` (P04 R-j). There, git on `/work` is the worker's own business.

The checks are written once, against a small trait `RepoView` (`loom-run::check`) with `head`,
`is_clean`, `blob_at(rev, path)`, `added_paths(base)`, `log(name)` and `pr()`. It has two
implementations:
- **`CloneView`:** git and files on `/work`, used only in the container;
- **`CapturedView`:** the inspection repository, the run's refs and the capture's logs, used on
  the host.

Loom's verdict uses only `CapturedView`.

### 10.7 What remains of `clone_git`, and how the rule is enforced

`clone_git` is removed: no host call on a worker's clone remains, and the container needs no
overrides. Its test cases (fsmonitor, filters, signing, hooks, includes, alternates) move to the
hostile-clone test below, where they prove that nothing of the clone runs on the host.

The rule is enforced in code (directive 6):

1. **Two types, before and after the start.** P03 makes the clone as an `UnstartedClone`
   (`loom-run`). Only it can run git (`UnstartedClone::git`), and the setup of §10.1 uses that.
   Starting the worker's container consumes it and leaves a `WorkerClone`, which has no `Deref`, no
   `as_path` and no git: only the launcher's mount and the capturer can take its path. Host helpers
   take paths of Loom's own folders.
2. **A guard at the one entry for git and files.** `loom_run::git::command` refuses a working
   directory or `-C` path inside `<data_dir>/runs/` with `GitError::WorkerClone`. Paths are
   canonicalised, and the runs root is registered once, when the `Runner` is made. The only way
   past it is `UnstartedClone::git`, which exists only until the start. `loom_run::jsonl::read`
   refuses the same root.
3. **A source check.** A test fails when `Command::new("git")` or `Command::new("gh")` appears
   outside `loom_run::git`, `loom::github` and the capture command. P06's `export.rs` moves onto
   `git::command` for this.
4. **A hostile clone.** An end-to-end test on the fake loop gives the worker a clone that tries
   every way in. Each of these points at a program that would write a marker file on the host:
   - `core.fsmonitor`;
   - a `filter` with a `.gitattributes` entry;
   - `core.hooksPath`;
   - an `include`;
   - `objects/info/alternates`;
   - a nested repository with its own hooks;
   - symlinked logs and a FIFO in `.git/loom/`.

   The run is captured, judged and pushed, and afterwards no marker exists.

### 10.8 Tests and CI

- **On Linux (CI):** the capture container needs Podman. The hostile-clone test runs with the
  Podman capturer. The image is a config value, `[capture] image`, which defaults to the worker
  image in production. The capture needs only `git` and `loom`, so CI uses the official
  `buildpack-deps:trixie-scm` (Debian with git), pinned by digest, with this build's `loom`
  mounted in. Container tests pull only pinned images (decision 0014), so no workflow changes.
- **On the local launcher:** the fake loop uses a `LocalCapturer`, which runs the same
  `loom kit capture` as a local process. The capture's logic is the same; only the sandbox is
  missing, as with P03's `LocalLauncher` (R-p).

### 10.9 Calls (Rulings, for Jann to check)

- **R-x The status is derived, not captured as text.** Decision 0058's "the clone's status" is the
  tree diff of head and snapshot in Loom's repository: one source, and no second parser. — Cost if
  wrong: none; a status file can be added to the capture.
- **R-y A failed capture is the run's failure,** and uses its retry. (Replaced by §11.4.) — Only the worker's own clone
  can make it fail. — Cost if wrong: one arm of R-e.
- **R-z "Pushed" is asked of GitHub,** not of the clone's remote-tracking ref. — The clone's refs
  are the worker's. — Cost: one `ls-remote` per implementer verdict.
- **R-aa The approved document travels in the call.** The shim sends its bytes, and Loom hashes
  them. — This removes the live read of the clone and gives P11 the exact text it approves. —
  Cost: up to 1 MiB per approval in `decider_calls`.
- **R-ab Limits:** capture timeout 120 s, bundle 1 GiB, logs 16 MiB each, documents 1 MiB, all in
  the server config. — Cost if wrong: a number.
- **R-ad The capture's image is configurable, the worker image by default.** CI uses a pinned
  Debian image with git and a mounted `loom`. — Building the full worker image in CI would need
  network installs and a protected workflow change. — Cost if wrong: the CI capture runs on another
  git version than production; the live test uses the real worker image.
- **R-ae `HEAD` must be the story branch** at capture time, or the capture fails (R-y). — Cost:
  none; the kit's rules already end every role on its branch.
- **R-ac `clone_git` goes.** — No caller is left. Decision 0058 keeps it "only where Loom must still
  run git on a clone it did not make", and there is no such place. — Cost: none.

### 10.10 Hardening from the research

A research pass checked §10.1–10.9 against git's own security model and comparable systems
(23 Dec 2026). The approach matches git's documented boundary: an untrusted repository comes in
"through the transport layer", and git commands never run inside it
(https://git-scm.com/docs/gitsecurityboundary). The edges needed these fixes. Each is part of the
task named in brackets.

- **H1 The bundle is copied before git sees it** [C3]. `run.bundle` is opened without following
  any link, must be a regular file under the cap, and is copied into a Loom temporary file. Its
  first line must be a v2 or v3 bundle header. Only the copy is fetched. — Otherwise a directory or
  link named `run.bundle` makes `git fetch` use the local transport and serve an attacker's
  repository, with alternates into other repositories (CVE-2022-39253 class).
- **H2 fsck on bundles is checked, not assumed** [C3]. `loom serve` refuses to start on a host git
  older than 2.48, where fsck on bundle fetches is complete (release notes 2.46–2.48). A test fetches
  a bundle with a bad tree (an entry named `.git`) and expects the refusal.
- **H3 No link is followed anywhere in a capture path** [C2, C8]. The untrusted reader opens every
  capture file from the capture folder with `openat2` and `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`
  (rustix), so a linked `logs/` folder can't lead out. `capture.json` must exist; a missing log
  reads as empty.
- **H4 Every push Loom makes is limited in content** [C7]. Before any push made with Loom's token:
  the head descends from the base (`merge-base --is-ancestor`), the range has no merge commit, and
  the changed paths are on the role's list: for the refiner, its design and plan paths; for the
  slicer, the epic's `tickets/`. Anything else blocks the run's finish with the paths named. P03's
  mirror fetches with `fetch.fsckObjects` too.
- **H5 Resource caps on the host side** [C2, C3, C7]. The capture folder's total size is checked
  (walk without following links, capped at `max_bundle_bytes` plus the log caps) before anything is
  read. The host git that reads bundle data runs with a memory and time cap. P06's `export_tree`
  checks sizes and the entry count with `cat-file --batch-check` first, caps them, and streams the
  blobs instead of holding them all in memory.
- **H6 The fetch takes exactly the two refs** [C3]. The refspec names `refs/loom/head` and
  `refs/loom/snapshot` only. Loom checks that the snapshot's only parent is head and that head
  descends from base. A run's `refs/runs/<id>/*` are deleted when its finish is done, and fetches
  into an inspection repository are serialised against each other and against `gc`.
- **H7 The guard closes its gaps** [C8]. `git::command` clears the environment and passes only an
  allowlist (no `GIT_DIR`, `GIT_WORK_TREE`, `GIT_CONFIG_*`, `GIT_ALTERNATE_OBJECT_DIRECTORIES`), and
  refuses any argument (positional path, `--git-dir`, `--work-tree`, `-c include.path=`, a
  `file://` URL) that resolves under the runs root, not only the working directory. The source check
  flags every `Command::new` (std and tokio) outside an allowlist of modules, not only the literal
  `"git"`.
- **H8 The capture container's Podman flags** [C2]: `--http-proxy=false` (Podman copies the host's
  proxy variables by default), `--cap-drop=all`, `--security-opt no-new-privileges`,
  `nosuid,nodev,noexec` on `/work` and `/out`, `--ulimit nofile` and `fsize`, `:Z` only on the
  per-run folders, and on timeout a kill plus `rm`. Before it starts, Loom checks that nothing of the
  worker's container is still running.
- **H9 Approvals are bound to the run and to head** [C5]. An approval is stored as (run, story,
  document path, sha-256). The verdict compares it with the blob at **head**, which is what gets
  pushed, and a match from another run or story doesn't count. The builder-check answer and the
  dispatch counts are the worker's claims: they are stored and shown labelled as such, and never
  decide a verdict alone.
- **H10 Checks inside the capture prove nothing** [C1, C6]. "`HEAD` is the story branch" runs in
  the worker's sandbox, so it only helps an honest worker fail early. The host decides from its own
  facts: for the implementer, GitHub's tip of `story/<key>` equals head; for the refiner and slicer,
  Loom pushes head to the branch itself. Ignored files are not in the snapshot (git's own meaning of
  "clean"), so a worker could hide uncommitted state behind `.gitignore`; that changes nothing that
  gets pushed. Ruled, not fixed.
- **H11 The slicer's commit changes only its files** [C7]. Loom writes each changed `tickets/` file
  as a blob with `hash-object -w --no-filters` and puts it into an index built from head with
  `update-index --index-info`. Every other entry stays head's, byte for byte. `add -A` on the export
  would let the export's own `.gitattributes` (`eol`, `ident`, `working-tree-encoding`) change the
  bytes, and would change modes outside `tickets/`.
- **H12 The worker's push authenticates the standard way** [C2, image]. The worker image sets
  `credential.https://github.com.helper` to `!gh auth git-credential`, which reads `GH_TOKEN` at push
  time. This is the standard pattern, and it works for private repos. The capture container gets no
  token, so the helper does nothing there.

- **H13 The worker's token is limited by GitHub** (decision 0059, Jann). A worker can copy its
  long-lived token out and use it after its verdict. P05 builds nothing for it: P07 merges only the
  judged commit (`gh pr merge --match-head-commit`), and the repo contract's R3 gains a ruleset that
  limits branches to `story/**` and `loom/**` and forbids tag changes. Short-lived per-run
  credentials are later work (umbrella §11).

Not adopted: running the worker without `--userns=keep-id`, so that its clone is owned by a sub-uid
and git's own `safe.directory` check (CVE-2022-24765) refuses host git there for free. It is good
defence in depth, but it changes P03's run model (cleanup through `podman unshare`, ownership of
every run file). The type, the guard and the hostile-clone test cover the same ground in code. —
Cost if wrong: one more layer missing; it can be added in its own story.

## 11. Addendum: Loom's faults are not the worker's (decisions 0060, 0061)

Status: waits for Jann's approval (refine step of the second addendum, 27 Dec 2026). Surfaced by the
final review's rounds 1–3. The ACs are unchanged; TU-05.4's "failed run" is one the worker failed.
Where this section and §4, §5 or §10 disagree, this section wins.

### 11.1 Intent

Loom's faults cost time, never a retry, a blocked item or paid work done twice. Today Loom knows
only "failed" and "interrupted", and capture, verdict and finish hang on the process that ran the
worker. So whatever breaks there ends in a new paid run or a blocked item.

**Not goals:** notifications and a health page (P19), a command that resumes or unblocks an item
(P13), more scheduling (P08), converting stored data (Loom is not in use).

**Approaches.** Chosen by Jann: every stage of a run is recorded, and the reconciler asks for the
next missing one. Not chosen: the driver retries inside the run's task (a restart loses finished
runs, the slot stays taken).

**What it uses:** `sqlx`, `clap`, `gh` and `git`, as today. The holds are Loom's own code: retry crates
wait inside one process, and these waits must outlive it and be readable from outside.

### 11.2 A fault has a place

`loom_core::fault::Fault { place, what }`. The place is where it happened, known from the typed error
at that spot and never read from a message:

| Place | Faults | Holds back |
|---|---|---|
| `host` | Podman, the worker image, the egress proxy, disk, sockets, the host's git, a token variable that is not set, `claude --version`, no price for the model | every run start and every capture |
| `claude` | rate limit, sign-in, API outage | every run start |
| `repository <owner/name>` | clone, fetch, push or `gh` fails while the repository can't be reached; its inspection repository is broken; the kit's repository too | the steps that use it |
| `component <id>` | its `component.toml` is unusable: bad URL or slug, no such default branch | its items' steps |
| `decider` | the decider is unavailable or failed | intakes, slicing reviews, run starts |
| `item <kind> <key>` | the step of one item fails while the places it uses work: GitHub refuses the merge, a brief can't be built | that item |

- **Reached or refused?** `gh` and a push fail the same way for an outage and for a refusal. After
  such a failure Loom asks once more for something harmless of that repository (`gh api
  repos/<slug>`, or `ls-remote`). If that works the fault is the item's, else the repository's.
- **The database** has no place: without it no pass runs and nothing can be recorded. The loop logs
  it and tries on the next tick, and `loom status` reports it.
- **The decider is asked before it is needed.** `Decider` gets a cheap `available()`. Every run start
  calls it first, so no paid worker is used to find out that the decider is away.
- **The planning repo can't be polled:** `repository` fault. The pass goes on from the last poll when
  there is one, so component work continues.
- **What stays the item's content still blocks at once,** as before: a push refused by H4, a branch
  that holds a person's commit, `loom plan check` errors, an escalation, a returned slicing.

### 11.3 Holds

A step that ends in a fault writes a **hold** (table `holds`: place, kind of step, what, since, tries,
next try, the items it holds back, and when it ended; ended ones stay as history). No step that needs
a held place starts, whatever its kind. The one exception is the try itself:

- **Only the kind of step that failed tries again, and only it ends the hold.** Kinds: poll, intake,
  start (a retry too), settle, finish, slicing PR, PR state. So while captures fail no new worker
  starts, and a clone that works does not end a hold that a failed push wrote.
- **A try is stopped only by holds that aren't due yet,** at any place it needs. So two kinds that
  hold each other's places can't wait for each other for ever.
- **Gaps:** one `poll_interval`, doubling, at most 15 minutes. A rate limit with a known reset waits
  until then. A failed sign-in and a missing price wait for a restart, which reads them anew.
- **One try at a time.** When the next try is due, the pass lets one step of that kind through and
  first moves the next try on, so ten waiting stories don't all hit the same broken thing.
- **It ends** when that try gets past the place. For a start that is: `available()` answered
  (`decider`), the worker has started (`host`, `repository`, `component`), its first real assistant
  message has come (`claude`). For every other kind the step is done. It also ends when no step of
  its kind that needs the place is due any more, so nothing waits for a try that never comes.
- **A restart** makes every hold due at once, except an item's and a rate limit with a known reset.
- **Slots** go only to steps that aren't held, so one badly configured component no longer takes
  the only slot.

One table in `loom_core::reconcile` maps each step to the places it needs. A new step is one line
there.

### 11.4 The stages of a run

```text
started → ended → captured → judged → closed
```

Each is stored in the run's record when it is done. `ended` frees the slot. The new step
`Settle { item, run }` does what is missing between `ended` and the verdict; `Finish` does the rest
and closes the run. Both can be repeated from any point, also in a new process: everything they need
is in the record, the clone, the capture folder and the inspection repository.

| How the worker ended | What follows |
|---|---|
| completed | capture, verdict, then `Finish`, `Retry` or `Block` as before |
| the decider escalated | capture, then `Finish` (the refiner's checkpoint) or `Block` |
| the worker's failure: the CLI failed, a cap | closed; the retry rules of R-e and R-f |
| Loom's fault or stop, an implementer | capture and checkpoint (§11.5), closed; the step starts again with the same attempt |
| Loom's fault or stop, a refiner or slicer | closed; the step starts again with the same attempt |

- **Data stays until `closed`.** The clone goes once the run is captured, the capture once it is
  closed. The sweep at a start removes only what belongs to no unclosed run that its item still
  needs; containers always go.
- **A capture fails the run only when the worker's clone caused it:** `loom kit capture` failed or
  ran out of time in its started container, the folder is invalid, or the bundle is refused. Anything
  else is a fault, and the capture is tried again.
- **The base is pinned.** Before the worker starts, its base commit is fetched into the inspection
  repository as `refs/runs/<id>/start`. The capture no longer reads the mirror. When the ref is
  missing (the inspection repository was made again), Loom fetches that commit from GitHub first.
- **A verdict that can't be made is a fault,** unless what can't be read is the worker's own data (a
  bad or oversized log, a tree over its caps): that is a finding.
- **A failed verdict can still be Loom's fault.** Two cases turn it into one, and the run then goes on
  like any other that Loom's fault ended:
  - a call of the run that the decider could not answer (`decider`);
  - an implementer whose only findings are "not pushed" or "no pull request", when a `repository`
    hold was there at some time during the run: GitHub was away for the worker too.
- **Jann may have been faster.** A verdict, or the next run of an interrupted implementer, can come
  hours later. Before either, Loom looks at the branch's pull request. If it names a run of this
  attempt and is merged or closed, there is nothing to judge or build: the finish records it, the
  story goes to `in-review`, and `pr_state` moves it on to `merged` or `blocked` as before.
- **A run whose data is really gone** (the disk lost it) is interrupted, as before.

### 11.5 An interrupted implementer goes on

A usage limit, an outage or a restart ends an implementer in the middle of paid work, and the next
one must not be judged for work it finds already done:
- **Checkpoint:** Loom pushes the captured head to the story branch, with the workers' token and
  R-f's lease. When the branch already contains that head there is nothing to push. A person's
  commit that the push would drop blocks the story, as everywhere.
- **Build log:** the capture's dispatch log is stored with the run (`runs.build_log`) and written
  into the next implementer's clone as `.git/loom/dispatches.jsonl` before it starts. So the stop
  hook, `loom kit check` and Loom's verdict count the tasks of the whole attempt, with no change to
  the checks.
- **No checkpoint, clean start.** When the worker's own clone can't be captured (it was stopped in
  the middle of a rebase) or its head doesn't descend from the base, the run stays Loom's and uses no
  retry. The next one starts as after R-f: pull request closed, branch reset, no build log.
- After a **worker's** failure nothing is carried over: R-f's clean start stays.

**Unattended spend stays bounded.** An item whose runs Loom ended in a row, after their worker had
begun to work, waits before the next: not after the first two, then 1 h, 2 h, 4 h, up to 24 h. The
wait is the item's hold, so it survives a restart. A run whose data was lost counts too, and so does
a rate limit without a known reset. A rate limit with a known reset neither counts nor breaks the row.

### 11.6 How the worker's end is told

- **Before the CLI starts, everything is Loom's.** The runner returns the typed fault instead of
  `Failed`, and the cause is stored: `StopCause::Loom { fault, worked }`, where `worked` says whether
  a real assistant message had come.
- **A real assistant message is the model's.** When the CLI gives up it writes one itself, with the
  model `<synthetic>` (our recorded sign-in failure has one). That one never counts, here, in §11.3
  or in §11.5.
- **After it, everything is the worker's,** except: Podman loses the container or an exec; the causes
  Loom already knows (`RateLimited`, `AuthFailed`, `Cancelled`, `NoPrice`); an outage; and a worker
  that failed after a call the decider could not answer (`decider` fault, §11.4).
- **An outage** is a run that ends (error result, non-zero exit, or the wall-time cap) while its last
  API answer was an error of these kinds, with no real assistant message after it: status 408 or 5xx, or
  no status (no response). A `billing_error`, `account_on_hold`, `oauth_org_not_allowed` or
  `model_not_found` is a `claude` fault as well: it is about Jann's account or Loom's configuration.
  The facts come from the CLI's `api_retry` events and its result. Any other API error, such as
  `invalid_request`, is the worker's. No real outage was recorded, so the fixtures are synthetic, say
  so, and end like the recorded sign-in failure, `<synthetic>` message included.

### 11.7 What runs here is known

The driver keeps the set of runs it is working on. A run leaves it when its end is stored; storing is
tried again until it works or the server stops. Slots and `Running` are counted from that set. An
open record outside it, found by any pass, is ended as interrupted.

### 11.8 The mirror

A failed fetch never removes the mirror. Loom clones a new one beside it and swaps them only when the
clone is complete; when that fails too, the old one stays and the step ends in a `repository` fault.

### 11.9 `loom status`

`loom status --config <path> [--json]` reads the database and nothing else. It needs no decider, no
App and no running server, and works on every platform.

```text
Loom is running · 1 of 1 slots in use · last pass 14:32

PAUSED  repository FPGSchiba/theos-editor   since 13:05
        git fetch failed: repository not found
        holds back: ED-12, ED-14 · next try 14:40

WAITING ED-9   since 11:20
        GitHub refuses to merge PR #31: required check missing
        next try 14:45
```

- `PAUSED` for every place but an item's, `WAITING` for an item's; then runs that are ended and not
  closed. With nothing held: `Nothing is paused.`
- The server writes the time of each pass (table `server_status`). Older than three poll intervals:
  `Loom is not running (last pass …)`.
- Exit code 0: nothing held; 1: something is held or Loom isn't running; 2: the configuration or the
  database can't be read, with the reason.
- A hold's text never holds a token (the errors are scrubbed already) and is cut at 400 characters.

### 11.10 How it is proven

No AC changes. The tests are tagged TU-05.4 (what uses the retry and what blocks), TU-05.1 (the
story still becomes a PR) and TU-05.6 (the slicing's merge), and drive the fake loop:

- each case of decision 0060's rounds 1–3, once as a fault that ends and once across a restart;
- a missing worker image with three ready stories: no run is counted, none is blocked, one try per
  gap, and all three finish when the image is back;
- a component with a bad URL first in order: the other component's story becomes a PR;
- an implementer stopped by a limit after its last task: the next run passes with no new task.

Some of P05's tests assert the replaced rules (two captures that fail on Loom's side block the story;
a finish that keeps failing blocks its item; five interruptions block). They are rewritten to the new
rule, not deleted, and the PR lists each one.

### 11.11 Calls (Rulings, for Jann to check)

- **R-af R-e is replaced** by §11.4 and §11.6; its counting per step and its `escalated` rule stay.
- **R-ag R-y and C-6 are replaced:** a capture fails the run only when the worker's clone caused it.
- **R-ah "An unjudged run is interrupted" is replaced:** it is judged later.
- **R-ai "Five interruptions block the item" is replaced** by growing waits of up to a day. — Nothing
  can unblock a story in P05. — Cost if wrong: about one paid run a day until someone looks.
- **R-aj "A finish failing for an hour blocks" is replaced** by the item's hold, for every step, so
  `merge_slicing` too. — Cost if wrong: an item waits, visibly, instead of being blocked.
- **R-ak Loom pushes an interrupted implementer's commits.** Of H4 only "descends from the base"
  applies, not the path list or the ban on merges: it is the same branch and the same token the
  worker could push with itself. — Without it a limit costs up to a whole window of work. — Cost if
  wrong: a checkpoint on a story branch.
- **R-al `runs`, `holds` and `server_status` are written into `0004_runs.sql` in place.** — It has
  never been on `main` and no real database has it. — Cost: a developer's throwaway database is made
  again.
- **R-am A capture that runs out of time in its container counts as the worker's,** also on a very
  slow host: the two look the same. — Cost if wrong: one retry.
- **R-an A run that ended while the database was down, on a server that then also stopped,** counts
  as interrupted. — Two faults at once; an implementer's commits are carried over by §11.5. — Cost:
  a refiner or slicer run again.
- **R-ao `Decider` gets `available()`,** which P11 implements. — Otherwise only a paid worker finds out
  that the decider is back. — Cost if wrong: one trait method.
- **R-ap "GitHub was away for the worker" is told from Loom's own `repository` holds,** any of them,
  as the planning repo is polled every minute. — The worker's word doesn't count. — Cost if wrong: an
  outage nobody but the worker met uses a retry, or a worker that never pushed gets one run more.
- **R-aq A pull request Jann merged or closed before the verdict is not judged.** — He decided. — Cost
  if wrong: a worker that closes its own pull request blocks its story instead of using a retry.

### 11.12 Left to the builder

Names beyond those above, the split of the modules, the columns' exact types, the wording of
`loom status` beyond the sample, and which harmless call asks whether a repository is reachable.
