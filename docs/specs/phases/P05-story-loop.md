# P05 · Story loop end to end — phase spec

Status: approved by Jann (decider approval, trial step 1) · 3 Dec 2026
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
- **R-e What a failed run is.** A run fails when it ends with any cause other than `Completed`, or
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
