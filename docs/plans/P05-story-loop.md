# P05 · Story loop end to end — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to
> implement this plan task-by-task, in a fresh session (`CLAUDE.md`). Steps use checkbox
> (`- [ ]`) syntax for tracking.

**Goal:** `loom serve` runs a `ready` story from a planning repo through a refiner run and a fresh
implementer run to a PR, and slices an epic without stories into a planning-repo PR, driven by a
reconciler, with the decider behind an interface (no decider in production until P11; a stand-in
only in tests), run records in PostgreSQL, and every TU-05 AC proven without a model.

**Architecture:** A pure reconciler in `loom-core` (`next_steps(&Facts) -> Vec<Step>`) decides;
the `loom` crate gathers the facts (poller, store, `gh`), executes each step in its own module,
drives one run per step through P03's `Runner` with P04's kit, and serves `ask_decider` over a
per-run Unix socket to a `Decider` implementation. Run records, events, decider calls, PRs and
seen items live in `loom-store`. The verdict of a run is P04's role check plus P06's R4/R8 rules
and the approvals in the run's decider calls.

**Tech Stack:** Rust (toolchain of `rust-toolchain.toml`, edition 2024); existing workspace crates
(`tokio`, `tokio-util`, `sqlx`, `serde`, `serde_json`, `schemars`, `toml`, `clap`, `thiserror`,
`anyhow` in the binary, `tracing`, `time`, `uuid`, `tempfile`); `rmcp` moves from a dev-dependency
of `loom-run` to a dependency of `loom` (the `loom kit decider` shim). External CLIs: `git`, `gh`,
`podman`, `claude`. Fork: Markdown, JSON.

**Spec:** `docs/specs/phases/P05-story-loop.md` (approved by Jann, 3 Dec 2026). Read it whole
before the first task: §4 holds decisions D1–D6 and rulings R-a to R-w, which bind every task; §5
the design and the step table; §6 the proof per AC. Decisions 0041–0046 (0041/0042 from P06's
review). Umbrella version 11: §3.1–3.2, §4, TU-05. P02's spec (state store, `StateSync`), P03's
(`Runner`, `RunSpec`, the launchers, the fake CLI), P04's (kit, brief, hooks, checks, dispatch log),
P06's (`RunLookup`, `may_start`, `ComponentStore`, `audit_task`, `GateConfig`, R4 and R8 rules).

**Order and waits:**
1. Before Task B1: P06 (#41) and the protected PR #44 have merged to `main`; merge `origin/main`
   into this branch (`ac-trace` reads TU-05 from the umbrella, and the code builds on P06). If either
   hasn't merged, stop and ask Jann; never copy or fake P06's types.
2. Task A1 (the fork PR) first, so Jann can review it while Part B runs. B1–B16 need only the fork
   branch; B17 needs the tag `kit-v1.1.0`.
3. Task B8 starts with the socket-in-a-container proof (spec §8 risk 1). If it fails, stop and ask.
4. Task B16 creates two GitHub repos: ask Jann for his OK at that step (outward-facing).

---

## Files and areas P05 touches

**Fork `FPGSchiba/bmad-method`** (local clone `D:\Projects\bmad-method`; branch `loom-kit-1.1.0`
from `main`; the PR waits for Jann, decision 0030):
- Modify: `overlay/refiner.md`, `overlay/implementer.md`, `hooks/hooks.json`,
  `.claude-plugin/plugin.json` (version `1.1.0`), `README.md` (change list).

**theos-loom, implementation PR** (`phase/P05-story-loop`; no protected path):
- `crates/loom-core/src/kit/{brief,mod}.rs`, `crates/loom-core/src/decider/{mod,context,verdict}.rs`,
  `crates/loom-core/src/reconcile/{mod,facts,step,rules,failure}.rs`, `crates/loom-core/src/lib.rs`
- `crates/loom-plan/src/{brief,copy,index,mirror}.rs` (and the index's module files),
  `crates/loom-plan/schemas/*` (regenerated)
- `crates/loom-store/migrations/0004_runs.sql`, `crates/loom-store/src/runs/{mod,record,events,decider_calls,prs}.rs`,
  `crates/loom-store/src/seen.rs`, `crates/loom-store/src/state/{apply,read,rows}.rs`, `crates/loom-store/src/lib.rs`
- `crates/loom-run/src/dispatch/{mod,openings,answers}.rs`, `crates/loom-run/src/hook/{mod,post_tool_use,session_start,stop}.rs`,
  `crates/loom-run/src/check/refiner.rs`, `crates/loom-run/src/clone_hooks.rs`, `crates/loom-run/src/lib.rs`,
  `crates/loom-run/Cargo.toml`
- `crates/loom/src/{cli,main,lib,kit_cmd}.rs`, `crates/loom/src/config.rs`, `crates/loom/src/serve.rs`,
  `crates/loom/src/poll.rs`, `crates/loom/src/facts.rs`, `crates/loom/src/reconciler.rs`,
  `crates/loom/src/step/{mod,intake,slice,slicing_pr,refine,implement,retry,block,pr_state}.rs`,
  `crates/loom/src/driver/{mod,plan_copy,spec,events}.rs`, `crates/loom/src/decider_socket.rs`,
  `crates/loom/src/decider_mcp.rs`, `crates/loom/src/verdict.rs`, `crates/loom/src/github.rs`,
  `crates/loom/src/run_lookup.rs`, `crates/loom/Cargo.toml` (+ `loom-gate`, `rmcp`, `toml`)
- `images/worker/Containerfile`
- Tests and fixtures: `crates/loom-core/src/reconcile/` unit tests, `crates/loom-store/tests/runs.rs`,
  `crates/loom-plan/tests/{copy,backlog}.rs`, `crates/loom-run/tests/{kit_hooks,kit_checks,clone_hooks}.rs`,
  `crates/loom/tests/{decider_socket,verdict,driver,loop_fake,loop_live,serve}.rs`,
  `crates/loom/tests/support/{stand_in,fake_gh,sandbox}.rs`, `crates/loom/examples/fake_claude.rs`,
  `crates/loom/tests/fixtures/sandbox/{planning,component}/**`, `crates/loom/tests/fixtures/serve/*.toml`
- READMEs: `crates/loom/README.md`, `crates/loom-store/README.md`, `crates/loom-core/README.md`,
  `crates/loom-run/README.md`, `crates/loom-plan/README.md`
- `Cargo.lock`; root `Cargo.toml` `[workspace.dependencies]` only if a new crate is needed.

**GitHub** (B16, with Jann's OK): two private repos, `FPGSchiba/loom-sandbox-planning` and
`FPGSchiba/loom-sandbox-component`.

**If `cargo deny` refuses a crate, or a task would need a protected path (`.github/**`, `gate/**`,
`xtask/**`, `deny.toml`, `CLAUDE.md`, `docs/decisions/**`, the umbrella), stop and ask Jann.**

## Global Constraints (umbrella §8, verbatim)

- **T1** Rust stable, pinned, edition 2024; `unsafe_code` forbidden; `Cargo.lock` committed;
  builds `--locked`. Crates: `loom-core` (domain, state machines), `loom-plan` (planning repo
  reader and validation), `loom-store` (PostgreSQL through `sqlx`, migrations with `sqlx migrate`), `loom-run` (containers,
  worktrees, Claude Code runs), `loom-gate` (contract checks and audit), `loom-context`
  (index, briefings, MCP tools), `loom-api` (Axum) as libraries; `loom` (server and CLI) and
  `xtask` as binaries. The UI lives in `web/` (React, TypeScript, pnpm).
- **T2** One user, one subscription. Loom is Jann's personal tool and is never offered to
  others with his Claude login.
- **T3** Models run only through the Claude Code CLI in headless mode (`claude -p` with streamed
  JSON output), signed in with Jann's personal plan in the run containers. No direct API calls
  from Loom. Switching to an API key later is a config change, not a code change.
- **T4** Loom runs in a dedicated VM on the home server (not an LXC, so rootless nested
  containers and per-container egress filtering work). Every worker and reviewer runs in its
  own rootless container with its own git worktree. Inside a run, subagents share that worktree
  only when they run one after another; subagents that write in parallel each get their own
  worktree and branch, merged back one at a time. Network only to public HTTP(S)
  destinations, through a proxy that records every destination in the run's log, so research
  tools work (decision 0013). No access to the home LAN, the database VM or any other private
  address range. Credentials: a
  fine-grained GitHub token scoped to the project's repos (contents and pull requests only).
  Commits and PRs appear under Jann's GitHub identity, as in theos-editor.
- **T4a GitHub App.** A Loom GitHub App, installed on the project's repos, is the only identity
  that posts `loom-review`, `loom-contract` and `loom-approval`. Branch protection pins these
  required checks to the App as their source, so nothing posted with Jann's token, and so
  nothing a worker posts, can satisfy them. The App never commits and never opens PRs. Its
  private key lives only in Loom's secret store, never in a container.
- **T4b Database.** Loom's state lives in PostgreSQL on Jann's dedicated database VM, in its own
  database and role. Only Loom's service reaches it. Worker containers never do, and the
  database's credentials never enter a container. Tests and CI use a throwaway PostgreSQL (a CI
  service container, or one started by `cargo xtask`), never the real database.
- **T5** Git only through the `git` command line; GitHub through `gh` or its REST API.
- **T6** All state is in git and PostgreSQL. Restarting Loom at any moment loses at most the
  running steps, which resume or retry from their last checkpoint.
- **T7** Library errors are typed (`thiserror`); `anyhow` only in binaries; logging with
  `tracing`. Every run's raw stream is kept for 30 days.
- **T8** Single sign-in for the cockpit (a passkey or password with a session cookie). Never
  exposed to the internet without the VPN or a reverse proxy in front. Secrets only in the
  server's secret store or environment, never in the planning repo.
- **T9** No telemetry. Embeddings and the index run locally.
- **T10** Escalations never contain internal numbering (§5.4).
- **T11** No worker, reviewer or decider run weakens a gate or posts a Loom check (only the App
  does, T4a). Loom never merges a PR that touches a protected path without `loom-approval`, and
  never edits Jann's planning files. Moves Jann makes on the board are his own edits (§3.2).
- **T12** Every AC below has at least one test tagged with its id. Loom's own repo meets the
  repo contract (§6.2), with theos-editor's gate as the model.
- **T13** The engineering directives of theos-editor's `CLAUDE.md` (maintainability first, use
  what exists, change the approach when fixes keep leaking, the gate is not a fortress) apply to
  Loom's own build.
- **T14** New models and new versions of the Claude Code CLI keep working without a code change
  or a new release of Loom. Model names and prices are data, loaded while Loom runs (a public
  price list, with Loom's config overriding it). Every run uses the latest CLI and records the
  version it used (decision 0016).

Phase constants (spec): brief format `2`, planning copy at `/plan` (`PLAN_ROOT`), decider socket
`<data_dir>/runs/<id>/decider.sock` mounted at `/loom/decider.sock`, brief at `/loom/brief.json`;
MCP server name `loom`, tool `ask_decider` (`mcp__loom__ask_decider`); shim `loom kit decider`;
decider log `.git/loom/ask-decider.jsonl`; builder-check answers in `.git/loom/dispatches.jsonl`;
design heading `## Decisions during refinement`; trailers `Loom-Story: <key>`, `Loom-Run: <run id>`;
slicing branch `loom/slice-<epic key>`; story branch `story/<key>` (P03's convention, unchanged);
`poll_interval` default 60 s; `max_runs` default 1; retries: one per step (refiner, implementer,
slicer); kit `1.1.0`, tag `kit-v1.1.0`; the stand-in's answer (verbatim, TU-05):
`Decide by the directives and record your assumption in the design.`

## Acceptance criteria (umbrella §9 P05, version 11, verbatim)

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

| AC | Tasks whose tests prove it |
|---|---|
| TU-05.1 | B3, B14, B15, B16 |
| TU-05.2 | B7, B9, B15, B16 |
| TU-05.3 | B2, B7, B8, B15 |
| TU-05.4 | B3, B12, B13, B15 |
| TU-05.5 | B5, B6, B15 |
| TU-05.6 | B3, B12, B15, B16 |

## Review Focus

Inputs and failures the spec implies but no AC names; each has its test in the owning task.

1. **Two passes race one step** (a run ends while a poll pass runs): the step runs once, the move
   happens once (per-item single flight in the reconciler, P02 idempotency keys). Test in B13.
2. **Loom restarts while a run is under way**: the run record without an end is closed as
   `interrupted`, its container is swept, the step starts again, and the story's retry is not used
   (R-e). Test in B13.
3. **Jann pushes a planning file that doesn't parse or fails `loom plan check`**: the items it
   breaks are skipped with a logged reason, every other item keeps moving, nothing crashes. Test in
   B11.
4. **A malformed or late call on the decider socket** (bad JSON, a call after the run ended, a
   decider error): the shim gets an error reply, the socket server keeps serving, the call is
   recorded as failed. Test in B8.
5. **`gh` or `git push` fails during a step** (network, rejected push, PR create error): the step
   fails without moving any state, the run is not counted as failed, and the next pass tries the
   step again. Test in B12.

## Shared vocabulary

Names every task uses. Exact field lists beyond these are the builder's (spec §9).

- `loom_core::kit::Brief` (format 2): P04's fields plus `run_id: RunId`, `story_runs: Vec<RunId>`
  and `plan_root: String`; `BRIEF_FORMAT = 2`; `PLAN_ROOT = "/plan"`;
  `DECISIONS_HEADING = "## Decisions during refinement"`; `WHAT_EXISTS_HEADING = "## What exists"`.
- `loom_core::decider`:
  `type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>`;
  `struct DeciderContext { project: String, item: ItemRef, run: Option<RunId>, work: Option<PathBuf> }`;
  `enum IntakeVerdict { Accepted, AcceptedWithNotes { notes: String }, Questions { questions: Vec<String> }, Escalated { reason: String } }`;
  `struct SlicingPr { repo: String, number: u64, epic: ItemRef, plan_check_clean: bool }`;
  `enum SlicingVerdict { Approved, Returned { reasons: Vec<String> }, Escalated { reason: String } }`;
  `enum DeciderError { Unavailable(String), Failed(String) }`;
  `trait Decider: Send + Sync { answer, approve (AskDecider, &DeciderContext) -> BoxFuture<Result<DeciderReply, DeciderError>>; review_slicing(&SlicingPr, &DeciderContext) -> …SlicingVerdict; intake_epic, intake_story(&ItemRef, &DeciderContext) -> …IntakeVerdict }`.
- `loom_core::reconcile`: `Facts`, `ItemFacts`, `RunFact { id, role, attempt: u8, outcome: RunOutcome }`,
  `enum RunOutcome { Running, Passed, Failed { note: String }, Escalated, NotCounted { why: NotCounted } }`,
  `enum NotCounted { RateLimited { resets_at }, AuthFailed, Interrupted }`,
  `enum Step { IntakeEpic { epic }, IntakeStory { story }, StartRun { item, role, attempt }, Finish { item, run }, Retry { item, role, failed: RunId }, Block { item, runs: Vec<RunId>, note }, ReviewSlicing { epic, pr: u64 }, MergeSlicing { epic, pr: u64 }, PollPr { item, pr: u64 }, Move { item, to: Target, cause: Cause } }`,
  `fn next_steps(facts: &Facts) -> Vec<Step>`,
  `fn outcome(cause: &StopCause, verdict_passed: bool, escalated: bool) -> RunOutcome`.
- `loom_store::runs::RunStore` (`new(pool)`): `start(&NewRun)`, `event(run, seq, &RunEvent)`,
  `end(run, &RunEnd)`, `call(run, &DeciderCall)`, `calls(run) -> Vec<DeciderCall>`,
  `runs_of(project, key) -> Vec<RunRow>` (since the item's last move to `queued`),
  `open() -> Vec<RunRow>` (no end), `pr(repo, number, story, run)`, `pr_for(repo, number)`,
  `pr_state(repo, number, state)`. `DeciderCall { seq, ask: AskDecider, reply: Option<DeciderReply>, error: Option<String>, head: String, at }`
  (`head`: the clone's commit when the call came). `RunInputs { prompt, brief: Brief, mounts: Vec<(String, String)> }`
  (container path, sha256 of the content).
- `loom_store::seen::SeenStore`: `get(project, key) -> Option<String>`, `set(project, key, hash)`.
- `loom_plan::copy::{files_for(&PlanningRepo, Role, key) -> Result<Vec<PathBuf>, CopyError>, copy_into(root, &files, dest)}`.
- `loom_run::dispatch::Template::BuilderCheck`; `loom_run::dispatch::answers::{record(work, &AnswerEntry), latest_builder_check(work) -> io::Result<Option<String>>}`.
- `loom_run::clone_hooks::install_commit_msg(work: &Path, story: &str, run: RunId) -> io::Result<()>`.
- `loom::verdict::{Evidence { answered: usize, approvals: Vec<Approval> }, Approval { document: String, head: String }, verdict(role, &Brief, work: &Path, &Evidence, &dyn PrView) -> Result<Report, CheckError>}`;
  `Evidence::from_log(work)` (in the container) and `Evidence::from_calls(&[DeciderCall])` (Loom's own).
- `loom::github::Gh` (`new(token_var)`): `create(dir, base, head, title, body) -> u64`,
  `view(repo, number) -> PrFacts { state, head_sha, title, body }`, `edit_body`, `close(comment)`,
  `merge_squash`.
- `loom::driver::Driver::run(&self, plan: RunPlan) -> Result<RunResult, DriverError>`.

---

## Part A: the fork (kit 1.1.0)

### Task A1: Kit 1.1.0 and its fork PR

**Files** (fork): `overlay/refiner.md`, `overlay/implementer.md`, `hooks/hooks.json`,
`.claude-plugin/plugin.json`, `README.md`.

- [ ] **Step 1:** branch `loom-kit-1.1.0` from the fork's `main`. In `refiner.md`, step 2: the
  design ends with the section `## Decisions during refinement`, one list entry per answered
  question: the question, the answer, and what the design does because of it (spec D6). In
  `implementer.md`, step 5: the PR body ends with the lines `Loom-Story: <key>` and
  `Loom-Run: <run id>` from the brief (`story.key`, `run_id`); commit trailers are added by Loom's
  hook. Decision 0048 (plan change allowed by Jann, 9 Dec 2026): in `refiner.md`, before step 1,
  research what exists (standards, tools, libraries, state of the art; the web is open) and give
  the design a section `## What exists` naming, for each part, what it uses with sources, or why
  custom work is needed; in `implementer.md`, ask the decider before building its own version of
  something the plan didn't foresee. Keep each overlay file under 8,000 characters.
- [ ] **Step 2:** `hooks/hooks.json`: a `PostToolUse` entry with matcher `Agent|Task` that runs the
  shim with `post-tool-use` (spec R-k). Manifest `version` `1.1.0`. README "Changes from upstream":
  one line per changed path, as P04's §5.2 requires.
- [ ] **Step 3:** run the fork's own tests (`npm test` or what its CI runs) and
  `scripts/superpowers.sh check`; read their output.
- [ ] **Step 4:** commit `feat: loom kit 1.1.0 (decisions in the design, PR trailers, builder-check answers)`,
  push, open the fork PR. It waits for Jann; never merge it. Note its URL in the trial record.

## Part B: theos-loom

### Task B1: Brief format 2 and the builder-check template (`loom-core::kit`, `loom-run::dispatch`)

**Files:** `crates/loom-core/src/kit/{brief,mod}.rs`, `crates/loom-run/src/dispatch/{mod,openings}.rs`,
`crates/loom-run/src/hook/session_start.rs`, `crates/loom-plan/src/brief.rs`, schemas.
**Produces:** `Brief` format 2, `PLAN_ROOT`, `DECISIONS_HEADING`, `Template::BuilderCheck`.

- [ ] **Step 1: tests.** Brief round-trips with `run_id`, `story_runs`, `plan_root`; a format-1
  brief is refused with an error naming the format; `brief::for_story` takes `run_id` and
  `story_runs` and sets `plan_root = "/plan"`; `classify` returns `BuilderCheck` for a prompt built
  from brainstorming's `builder-check-prompt.md` (opening phrase, decision 0039) and the four
  existing templates still classify as before; `session-start` prints the story file as
  `/plan/<file>`. Regenerate the schemas (`loom kit schemas`) and assert the committed ones match.
- [ ] **Step 2–5:** FAIL, implement, PASS (`cargo nextest run -p loom-core -p loom-plan -p loom-run`),
  commit `feat(kit): brief format 2 and the builder-check template (P05)`.

### Task B2: The `Decider` interface and the test stand-in (`loom-core::decider`)

**Files:** `crates/loom-core/src/decider/{mod,context,verdict}.rs`, `crates/loom/tests/support/stand_in.rs`.
**Produces:** see Shared vocabulary. **The stand-in lives only under `crates/loom/tests/support/`.**

- [ ] **Step 1: tests** (in `crates/loom/tests/stand_in.rs`, `// AC: TU-05.3`): the stand-in
  answers every question with the exact constant text and `decided_by: stand-in`; it approves a
  design when `latest_builder_check(work)` contains `nothing important left` (case-insensitive) and
  returns it with the builder's questions as `reasons` otherwise; it approves a plan when the
  run's design was approved (from the calls it is given); `review_slicing` approves when
  `plan_check_clean`, else returns; both intakes accept. A test asserts `loom`'s library has no
  item named like the stand-in (grep of `crates/loom/src` for `StandIn`/`stand_in` is empty).
- [ ] **Step 2–5:** FAIL, implement the trait and types (docs on each), PASS, commit
  `feat(core): the decider interface (P05)`.

### Task B3: The reconciler's rules (`loom-core::reconcile`)

**Files:** `crates/loom-core/src/reconcile/{mod,facts,step,rules,failure}.rs`.
**Produces:** `Facts`, `Step`, `next_steps`, `outcome` (Shared vocabulary).

- [ ] **Step 1: tests**, one per row of spec §5.3 and per arm of R-e, each tagged with its AC:
  new ready epic → `IntakeEpic`; epic `slicing` without slicer run → `StartRun{Slicer, 1}`; slicer
  passed → `Finish` (opens the slicing PR); PR open → `ReviewSlicing`; approved and `auto` →
  `MergeSlicing`; `review` → nothing (TU-05.6); slicing PR merged → `Move` epic `active` plus each
  story `queued`; queued story with deps merged, `may_start` and under `max_runs` → `StartRun{Refiner, 1}`
  (TU-05.1); deps not merged, `may_start` false, or `max_runs` reached → nothing; paused or dropped
  → nothing; refiner `Passed` → `Finish`; `Escalated` → `Finish` then `Block` (checkpoint pushed);
  first `Failed` → `Retry`; second `Failed` of the same step → `Block` naming both runs
  (TU-05.4); a refiner that needed its retry leaves the implementer one retry; `NotCounted` →
  `StartRun` again with the same attempt, but not before `resets_at` and never while `auth_failed`;
  `in-review` → `PollPr`; epic with all stories merged → `Move` to `done`; a changed `ready` epic
  in `active` → `IntakeEpic`; re-intake accepted queues only stories without a state; a backlog story whose intake returns
  questions or escalates → `Move` to `queued` then `Block` (R-w); an epic intake with questions →
  `Block`; `outcome`
  maps every `StopCause` (P03) as R-e says.
- [ ] **Step 2–5:** FAIL, implement `next_steps` as one `match` per item kind and state (pure; no
  I/O), PASS (`cargo nextest run -p loom-core`), commit `feat(core): the reconciler's rules (P05)`.

### Task B4: Stories without an epic in the store and the mirror

**Files:** `crates/loom-store/src/state/{apply,read,rows}.rs`, `crates/loom-plan/src/mirror.rs`,
`crates/loom-plan/src/index*` (backlog stories), `crates/loom-plan/src/brief.rs`,
`crates/loom-plan/tests/backlog.rs`, `crates/loom-store/tests/state_*.rs`.

- [ ] **Step 1: tests:** `apply` accepts a story move with `epic: None` (no `UnknownEpic`) and
  rebuild/verify still agree; the mirror writes backlog stories to
  `_state/<component>/backlog.toml` and `loom plan check` accepts that file; the index lists a
  component's `backlog/` stories with no epic, and `brief::for_story` builds their brief (D4,
  decision 0045).
- [ ] **Step 2–5:** FAIL, implement, PASS (`cargo nextest run -p loom-store -p loom-plan`, with
  `cargo xtask db up` for PostgreSQL), commit `feat(store): stories without an epic (P05)`.

### Task B5: Run records (`loom-store::runs`, `loom-store::seen`)

**Files:** `crates/loom-store/migrations/0004_runs.sql`, `crates/loom-store/src/runs/*`,
`crates/loom-store/src/seen.rs`, `crates/loom-store/tests/runs.rs`, `crates/loom/src/run_lookup.rs`.
**Produces:** `RunStore`, `SeenStore` (Shared vocabulary); `loom::run_lookup::StoreRunLookup`
implementing P06's `RunLookup`.

- [ ] **Step 1: tests:** a run's start, events (typed, in order), decider calls and end read back
  equal; `inputs` (prompt, brief, mount hashes) are stored and read back (`// AC: TU-05.5`);
  `runs_of` returns only runs started after the story's last move to `queued`; `open()` lists runs
  without an end; `StoreRunLookup::run_for_pr` returns `RunRecord { story, runs }` with every run of
  that story (decision 0042) and `None` for an unknown PR; `seen` get/set round-trip. Tables:
  `runs`, `run_events`, `decider_calls`, `story_prs`, `seen_items` (spec R-h; runtime queries).
  The migration number is the next free one after P06's `0003_component.sql`.
- [ ] **Step 2–5:** FAIL, implement, PASS, commit `feat(store): run records and seen items (P05)`.

### Task B6: The planning copy (`loom-plan::copy`)

**Files:** `crates/loom-plan/src/copy.rs`, `crates/loom-plan/tests/copy.rs`.

- [ ] **Step 1: tests** against `crates/loom/tests/fixtures/planning/` (P01's): the refiner's
  files are the story (and its plan file if any), its epic file, `directives/project.md` (if
  present), the component's `directives/*.md`, `vision.md` and everything under `canon/`; the
  implementer's are the story and the directives only (`// AC: TU-05.5`); a backlog story has no
  epic file; `copy_into` copies them keeping their relative paths and nothing else; an unknown key
  is `CopyError::UnknownItem`.
- [ ] **Step 2–5:** FAIL, implement (one function decides per role, R-i), PASS, commit
  `feat(plan): the files a role reads (P05)`.

### Task B7: Hooks and checks for decisions and trailers (`loom-run`)

**Files:** `crates/loom-run/src/hook/{mod,post_tool_use}.rs`, `crates/loom-run/src/dispatch/answers.rs`,
`crates/loom-run/src/check/refiner.rs`, `crates/loom-run/src/clone_hooks.rs`,
`crates/loom-run/tests/{kit_hooks,kit_checks,clone_hooks}.rs`, hook fixtures.

- [ ] **Step 1: tests:** `post-tool-use` for an `Agent` call whose prompt classifies as
  `BuilderCheck` appends its final answer to the dispatch log, and is silent for other templates
  and without a role (fixture JSON from the hooks documentation; if the answer has no stable field
  there, use the `tool_response` text and record that in the fixture's comment, spec §8 risk 2);
  `latest_builder_check` returns the last one. The refiner check fails a design without
  `## Decisions during refinement`, and one whose section has fewer list entries than the answered
  count (from `.git/loom/ask-decider.jsonl`, or the `answered` argument when given), and passes
  otherwise (`// AC: TU-05.3`). It also fails a design without a non-empty `## What exists`
  section (decision 0048; plan change allowed by Jann, 9 Dec 2026). `install_commit_msg` makes `git commit -m "feat: x"` in a fixture
  clone produce both trailers once, and a second commit with the trailers already present gets no
  duplicate (`// AC: TU-05.2`).
- [ ] **Step 2–5:** FAIL, implement (the check takes `answered: Option<usize>`; update P04's
  callers), PASS, commit `feat(run): builder-check answers, decisions and trailers (P05)`.

### Task B8: `ask_decider` over the socket (`loom::decider_socket`, `loom kit decider`)

**Files:** `crates/loom/src/decider_socket.rs`, `crates/loom/src/decider_mcp.rs`,
`crates/loom/src/kit_cmd.rs`, `crates/loom/src/cli.rs`, `crates/loom/Cargo.toml` (`rmcp` as a
dependency; remove it from `loom-run`'s dev-dependencies if nothing there uses it any more),
`crates/loom/tests/decider_socket.rs`. Linux only for the socket (`cfg(unix)`).

- [ ] **Step 1: the container proof first** (spec §8 risk 1): a test that starts P03's test image
  with `--userns=keep-id`, a socket created by the test process in a run directory mounted at
  `/loom/decider.sock`, and connects to it from inside. If it fails, stop and ask Jann.
- [ ] **Step 2: tests:** `serve_run` reads one JSON line `{"ask": …}`, calls `Decider::answer` or
  `approve` by `kind`, writes `{"reply": …}`, records the call with the clone's `HEAD` in
  `RunStore`; bad JSON, a decider error and a call after cancel each get `{"error": …}`, are
  recorded, and the server keeps serving (Review Focus 4). `loom kit decider --socket <p> --log <f>`
  speaks MCP on stdio (an `rmcp` client in the test lists `ask_decider` with P04's input schema,
  calls it, gets the stand-in's reply) and appends ask and reply to the log (`// AC: TU-05.3`).
- [ ] **Step 3–5:** FAIL, implement, PASS, commit `feat(loom): ask_decider over a run's socket (P05)`.

### Task B9: The verdict (`loom::verdict`)

**Files:** `crates/loom/src/verdict.rs`, `crates/loom/src/kit_cmd.rs`, `crates/loom/Cargo.toml`
(+ `loom-gate`), `crates/loom/tests/verdict.rs`.

- [ ] **Step 1: tests:** refiner: passes with the design and plan approved after their last
  change; fails when an approval is missing, or came before a later commit that changed the
  document (`git log <head>..HEAD -- <doc>` not empty), or when the Decisions section is short (R-v,
  R-l). Implementer: P04's checks plus P06's R8 rule over the branch's commits and the PR title with
  `RunRecord { story, runs: story_runs }` from the brief, both trailers in the PR body, and P06's R4
  rule finding a tag for every criterion of the brief; each failure names what is missing
  (`// AC: TU-05.2`). `loom kit check` and the stop hook use `verdict` with `Evidence::from_log`;
  the driver uses `Evidence::from_calls`.
- [ ] **Step 2–5:** FAIL, implement (call P06's rule functions; don't re-implement R4 or R8), PASS,
  commit `feat(loom): the run verdict with R4, R8 and approvals (P05)`.

### Task B10: GitHub through `gh` (`loom::github`)

**Files:** `crates/loom/src/github.rs`, `crates/loom/tests/support/fake_gh.rs` (a fake `gh` that
records calls and serves PR state from a JSON file), `crates/loom/tests/github.rs`.

- [ ] **Step 1: tests** with the fake `gh` on `PATH`: `create` returns the PR number; `view` parses
  state, head and body; `edit_body`, `close` with a comment and `merge_squash` issue the expected
  commands; the token is passed as `GH_TOKEN` from the named variable and never appears in an
  error, a log line or a recorded argument; a failing `gh` is a typed `GithubError` naming the
  command (Review Focus 5).
- [ ] **Step 2–5:** FAIL, implement (`tokio::process`), PASS, commit `feat(loom): pull requests through gh (P05)`.

### Task B11: The poller and the facts (`loom::poll`, `loom::facts`)

**Files:** `crates/loom/src/poll.rs`, `crates/loom/src/facts.rs`, `crates/loom/tests/poll.rs`.

- [ ] **Step 1: tests:** the poller clones the planning remote into its own directory, fetches,
  reads it (`loom_plan::read`); `content_hash` of an epic covers its file, its `tickets.toml` and
  its story file set, so adding a story changes it; a story's covers its file. `gather` builds
  `Facts`: `changed` against `seen_items`, dependency gating with `DependencyGraph::waits_for`,
  `may_start` with `RunPurpose::Compliance` for `origin: compliance`, run outcomes from `RunStore`,
  PRs from `story_prs`; a merge commit recorded as Loom's slicing merge doesn't mark the epic
  changed. A planning file that doesn't parse, or items with `loom plan check` errors, are left out
  with a logged reason while the rest are gathered (Review Focus 3).
- [ ] **Step 2–5:** FAIL, implement, PASS, commit `feat(loom): the planning poller and the facts (P05)`.

### Task B12: The driver and the steps (`loom::driver`, `loom::step::*`)

**Files:** `crates/loom/src/driver/{mod,plan_copy,spec,events}.rs`, `crates/loom/src/step/*`,
`crates/loom/examples/fake_claude.rs`, `crates/loom/tests/{driver,steps}.rs`.

- [ ] **Step 1: the fake CLI.** `fake_claude` is a Rust example binary that P03's local launcher
  runs as `claude` (it answers `update` and `--version` like P03's fake): by `LOOM_ROLE` and a
  script file named in its environment, a refiner writes the design (with its Decisions section),
  asks a question and two approvals through `loom kit decider` as an MCP client, writes the plan
  with every criterion verbatim, and commits; an implementer writes a test tagged `AC: <id>` per
  criterion, commits, pushes and "opens a PR" with the fake `gh`; a slicer writes two stories with
  `tickets.py`-shaped files (or calls `uv run tickets.py` when the test provisions it). Scripts can
  make it fail (exit 1) or skip a step, for the retry cases. It prints a stream-json transcript.
- [ ] **Step 2: tests** (Linux; local launcher; local bare remotes; fake `gh`; throwaway
  PostgreSQL; the stand-in):
  - driver: a run gets its planning copy at `/plan` (local launcher: a path mapped the same way),
    brief format 2 with `story_runs`, the socket, the `commit-msg` hook, `--disallowedTools` and
    `--mcp-config` naming `loom kit decider`; events and inputs land in `RunStore`; the verdict is
    stored.
  - steps: `refine` → push (R-g) → `refined`; escalated refiner → checkpoint pushed, `blocked`;
    `implement` → `story_prs` row, PR body with the "Loom" section (R-n) → `in-review`; `retry` of an
    implementer closes the old PR with a comment and resets the branch with
    `--force-with-lease=story/<key>:<sha>` to the refined commit (`// AC: TU-05.4`); a lease that
    fails → `blocked` with that reason; `block` names both runs and causes; `pr_state` merged →
    `merged`, closed → `blocked`; `slice` + `slicing_pr` → keys, plan check, only the epic's
    `tickets/` changed, branch `loom/slice-<key>` pushed with the planning token, PR opened;
    `MergeSlicing` with `auto`; nothing with `review` until the fake remote shows Jann's merge
    (`// AC: TU-05.6`); a failing `gh` or push leaves the state unmoved and the run uncounted
    (Review Focus 5).
- [ ] **Step 3–5:** FAIL, implement (one module per step, one line in the dispatch), PASS, commit
  `feat(loom): the run driver and the loop's steps (P05)`.

### Task B13: The reconciler loop (`loom::reconciler`)

**Files:** `crates/loom/src/reconciler.rs`, `crates/loom/tests/reconciler.rs`.

- [ ] **Step 1: tests:** one pass gathers facts, calls `next_steps`, executes each step, and runs
  again when a run ends (a channel from the driver) or on the poll timer; two triggers at once run
  one step once (per-item single flight; P02 idempotency keys) (Review Focus 1); after a simulated
  restart, a run record without an end is closed as `interrupted`, `PodmanLauncher::sweep` /
  `Workspace::sweep` run first, and the step starts again without using the retry (Review Focus 2,
  `// AC: TU-05.4`); a pass with an `AuthFailed` run starts nothing further.
- [ ] **Step 2–5:** FAIL, implement (`tokio`, `CancellationToken`), PASS, commit
  `feat(loom): the reconciler loop (P05)`.

### Task B14: `loom serve` and its config

**Files:** `crates/loom/src/{config,serve,cli,main}.rs`, `crates/loom/tests/fixtures/serve/*.toml`,
`crates/loom/tests/serve.rs`.

- [ ] **Step 1: tests:** the config parses with every key of R-r (planning repo URL and branch,
  `data_dir`, `poll_interval`, `max_runs`, caps per role, P03's `[run]`, P06's audit and gate
  values, `[decider]`, and the **names** of the variables for the database URL, the Claude token,
  the worker GitHub token and the planning token); unknown keys are errors; a secret's value never
  appears in `Debug` output or an error. `loom serve --config <file>` exits non-zero before
  touching the database or the network: without `[decider]`, or with any kind, with
  "no decider configured: Loom starts no worker without one (P11)" (`// AC: TU-05.1`); without the
  App's id or key, with P06's error (R-s). The server's composition function (used by the tests
  with the stand-in) starts the poller, reconciler, P02's `StateSync` (its own clone) and P06's
  `audit_task`, and shuts all down on cancel.
- [ ] **Step 2–5:** FAIL, implement, PASS, commit `feat(loom): loom serve and its config (P05)`.

### Task B15: The loop end to end, without a model

**Files:** `crates/loom/tests/loop_fake.rs`, `crates/loom/tests/support/sandbox.rs`,
`crates/loom/tests/fixtures/sandbox/{planning,component}/**`.

- [ ] **Step 1: fixtures.** Sandbox planning repo: `loom.toml`, `vision.md`, project directives,
  component `sandbox` (`component.toml` with `repo`, `default_branch = "main"`, `kit_version`,
  `slicing = "auto"`) with one initiative holding: a `ready` epic with one `ready` story of two
  criteria and no dependencies; a `ready` epic without stories; and a second component
  `sandbox-review` with `slicing = "review"` and a `ready` epic without stories; one `ready` backlog
  story. Sandbox component: a tiny Rust crate (`Cargo.toml`, `src/lib.rs`, `rust-toolchain.toml`,
  `CLAUDE.md`, README). `loom plan check` passes on the planning fixture.
- [ ] **Step 2: tests** (Linux, like every socket test; server composition with the stand-in, fake
  CLI, local remotes made from the fixtures, fake `gh`, throwaway PostgreSQL), each with its tag:
  - TU-05.1: the story reaches `in-review` with no input; two runs; one PR.
  - TU-05.2: P06's R8 passes on the PR with `StoreRunLookup`; R4 finds both criteria's tags.
  - TU-05.3: the question is in `decider_calls` with the stand-in's answer; the design's section
    lists it.
  - TU-05.4: a scripted refiner failure → retry in a new clone → passes; scripted twice → `blocked`
    with both runs; same for the implementer.
  - TU-05.5: the implementer's stored prompt, brief and mounts hold none of the refiner's assistant
    texts, its session id or its prompt; its mounts are the story and directives only; its raw stream
    holds none of the refiner's message ids.
  - TU-05.6: `auto` epic → slicing PR merged by Loom → epic `active`, its stories `queued`, no new
    intake; `review` epic → PR open, epic `slicing`; after the fake remote merges it as Jann → `active`.
  - The backlog story runs through intake → `queued` → … → `in-review` (D4).
- [ ] **Step 3–5:** FAIL, implement what is missing, PASS, commit `test(loom): the story loop end to end (P05)`.

### Task B16: The worker image, the sandbox repos and the live test

**Files:** `images/worker/Containerfile`, `crates/loom/tests/loop_live.rs`, `crates/loom/README.md`.

- [ ] **Step 1:** the Containerfile (R-t): Debian slim pinned by digest (P03's test base), a user
  with the build argument `UID`, `git`, `gh`, `uv`, `curl`, `rustup` (no toolchain), the Claude CLI
  by its native installer, `loom` copied from the build context. A container test (Linux, CI)
  builds it with a `loom` from this build and checks each tool answers `--version`.
- [ ] **Step 2: ask Jann** for his OK to create `FPGSchiba/loom-sandbox-planning` and
  `FPGSchiba/loom-sandbox-component` (private), then create them with `gh repo create` and push the
  fixtures of B15 as their first commits. Record the URLs in `crates/loom/README.md`.
- [ ] **Step 3:** `loop_live.rs` (R-u), ignored with
  `#[ignore = "needs a Claude login, Podman, network and the GitHub sandbox repos; spends usage; run by hand (decision 0044)"]`:
  restore both repos to the fixtures with a new commit (no force push), close leftover PRs, delete
  leftover `story/*` and `loom/slice-*` branches; run the server composition with the stand-in, the
  worker image and the pinned kit until the story's PR exists and the `auto` epic is `active`; assert
  TU-05.1, 05.2, 05.3, 05.6 on GitHub (`// AC:` tags). The README gives the command:
  `cargo nextest run -p loom --run-ignored only loop_live` with the variables it needs.
- [ ] **Step 4:** commit `feat(loom): the worker image and the live loop test (P05)`.

### Task B17: READMEs, pin, gate and PR

- [ ] **Step 1:** READMEs of `loom`, `loom-core`, `loom-store`, `loom-run`, `loom-plan` describe what
  P05 added (`loom serve`, the config, the decider seam, run records, the planning copy, the image).
- [ ] **Step 2:** after Jann merged the fork PR and the tag `kit-v1.1.0` exists, pin it in
  `crates/loom-run/tests/fixtures/kit.toml` and the sandbox fixtures' `kit_version`; until then
  the pin is the fork branch, and the PR says so.
- [ ] **Step 3:** `cargo xtask gate` on Linux (or Windows for what builds there, plus CI for the
  Linux-only tests); read its output; every TU-05 AC has a tagged test (`ac-trace`).
- [ ] **Step 4:** push, open the PR `feat(loom): the story loop end to end (P05)` with the filled
  template, every `Ruling:` of spec §4.2 and any new ones, and the trial record's link. Don't enable
  auto-merge (the review step decides).

## Part C: the worker's clone is data only (decision 0058, spec §10)

Added in the addendum's refine step (23 Dec 2026), built in a fresh implementation session on
PR #50, before the review loop resumes at round 2. Read spec §10 whole first. The ACs don't change;
each task names the TU-05 ACs its tests keep proving.

**Order:** C1 → C2 → C3 → C4 → C5 → C6 → C7 → C8 → C9. C8 switches on the guard: only then must no
host call on a worker's clone remain. Until C8, the old paths may coexist with the new ones.

**Shared vocabulary (Part C):**
- `loom_run::capture::{Capturer, CaptureSpec { run: RunId, work: &WorkerClone, out: PathBuf, base: String, branch: String, limits: CaptureLimits }, Capture { dir: PathBuf, manifest: Manifest }, CaptureError}`;
  `PodmanCapturer` (Linux) and `LocalCapturer` (tests).
- `loom_run::capture::Manifest { format: 1, run: RunId, base, head, snapshot, logs: Vec<LogEntry { name, state: Present | Cut | Absent }> }`.
- `loom_run::UnstartedClone` (made by `Workspace::prepare`): `git(args)` for the setup before the
  start; `start(self) -> WorkerClone`, called only by the launcher. `loom_run::WorkerClone`: no
  `Deref`, no `as_path`, no git; `mount_source()` is `pub(crate)` to the launcher and the capturer.
- `loom::inspect::{InspectRepo, Inspect}`: `InspectRepo::open(data_dir, repo: &RepoId) -> Result<Self, InspectError>`,
  `refresh_from_mirror(&mirror)`, `fetch_bundle(&Capture) -> Result<RunRefs { head, snapshot }, InspectError>`,
  `push(url, rev, branch, auth)`, `path()` (a Loom-owned bare repository).
- `loom_run::check::RepoView` (trait): `head() -> String`, `is_clean() -> bool`,
  `blob_at(rev, path) -> Option<Vec<u8>>` (capped), `added_paths(base) -> Vec<String>`,
  `log<T>(name) -> Vec<T>`, `pr() -> Option<PrView>`; `CloneView` (container) and
  `loom::verdict::CapturedView` (host).
- `DeciderCall` gains `document_sha256: Option<String>` and `document: Option<Vec<u8>>`;
  `Evidence.approvals: Vec<Approval { document: String, sha256: String }>`.
- Config `[capture]`: `timeout` (120 s), `max_bundle_bytes` (1 GiB), `max_log_bytes` (16 MiB),
  `max_document_bytes` (1 MiB).

### Task C1: `loom kit capture` (inside the sandbox)

**Files:** `crates/loom/src/kit_cmd.rs`, `crates/loom/src/capture_cmd.rs`, `crates/loom/src/cli.rs`,
`crates/loom/tests/capture_cmd.rs`. **ACs:** TU-05.1.

- [ ] **Step 1: tests** (temporary repos, the command run as a process): a clone with commits on top
  of a base, an uncommitted change, an untracked file and a `.gitignore`d file → `run.bundle`
  verifies (`git bundle verify` in a fresh repo holding the base) and holds `refs/loom/head` = HEAD
  and `refs/loom/snapshot`, whose parent is HEAD and whose tree has the change and the untracked
  file, not the ignored one; the clone's index and HEAD are unchanged afterwards; the three logs are
  copied; a log over the cap is cut and marked `Cut`; a symlinked or FIFO log is `Absent` and not
  followed; `capture.json` names base, head, snapshot; a base that isn't an ancestor of HEAD, or a
  missing clone, exits non-zero with a reason.
- [ ] **Step 2–5:** FAIL, implement (git CLI inside the sandbox: `GIT_INDEX_FILE` + `add -A` +
  `write-tree` + `commit-tree -p HEAD`, then `bundle create <file> <base>..refs/loom/head refs/loom/snapshot`;
  `HEAD` not on `--branch` exits non-zero)
  after `update-ref` in the clone; logs copied with `loom_run::jsonl`'s regular-file rules), PASS,
  commit `feat(cli): loom kit capture writes a run's data (P05)`. (H10: the branch check here only fails an honest worker early.)

### Task C2: The capturer (`loom-run::capture`) and `WorkerClone`

**Files:** `crates/loom-run/src/capture/{mod,podman,local,manifest}.rs`, `crates/loom-run/src/workspace.rs`,
`crates/loom-run/src/runner/*`, `crates/loom-run/src/launcher/*`, `crates/loom-run/tests/capture.rs`.
**ACs:** TU-05.1, TU-05.4.

- [ ] **Step 1: tests:** `PodmanCapturer` (Linux; `buildpack-deps:trixie-scm` pinned by digest, this
  build's `loom` mounted, spec R-ad; the config's `[capture] image` defaults to the worker image): the container runs
  with `--network none`, no `--env`, `--read-only`, `--pids-limit`, `--memory`, the clone at `/work`
  and the empty capture folder at `/out` as its only mounts (asserted from `podman inspect`), is
  labelled `loom.run=<id>` and removed afterwards; a capture that exceeds `timeout` is stopped and
  returns `CaptureError::Timeout`; the manifest is read with `jsonl`'s rules and a sha it names that
  isn't in the bundle is `CaptureError::Invalid`. `LocalCapturer` runs the same command as a
  process. `WorkerClone` exposes no path and no git outside the crate, and an `UnstartedClone` used
  after `start` doesn't compile (compile-fail doc tests); P03's workspace setup, the `commit-msg`
  hook and the base-commit read go through `UnstartedClone::git`.
- [ ] **Step 1b: hardening tests (spec §10.10):** H8: `podman inspect` shows `--http-proxy=false`,
  `cap-drop=all`, `no-new-privileges`, `nosuid,nodev,noexec` on both mounts, the ulimits, `:Z` only on
  the per-run folders; a timeout kills and removes the container; the capture refuses to start while
  the worker's container still runs. H3: the capture folder is read with `openat2`
  (`RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`); a `logs/` that is a symlink to a host folder reads
  nothing; a missing `capture.json` is `CaptureError::Invalid`. H5: a capture folder over its total
  cap is refused before anything is read. H12: in the worker image, a `git push` over HTTPS to a test
  server asks the credential helper, which answers from `GH_TOKEN`.
- [ ] **Step 2–5:** FAIL, implement (generic `Podman::run_detached`/`wait`, not the worker
  `Session`; the image's `credential.https://github.com.helper`), PASS, commit
  `feat(run): a sandboxed capture of each run (P05)`.

### Task C3: The inspection repository (`loom::inspect`)

**Files:** `crates/loom/src/inspect.rs`, `crates/loom/tests/inspect.rs`. **ACs:** TU-05.1, TU-05.2.

- [ ] **Step 1: tests:** `open` creates `<data_dir>/inspect/<owner>/<name>.git` bare, with
  `transfer/fetch/receive.fsckObjects=true`, `core.hooksPath` and `core.fsmonitor` off, no
  `info/attributes`; `refresh_from_mirror` fetches `refs/heads/*` into `refs/remotes/origin/*`;
  `fetch_bundle` stores `refs/runs/<id>/{head,snapshot}` and refuses a bundle over
  `max_bundle_bytes`, a corrupt object (fsck), and a manifest whose shas differ from the bundle's
  refs; `push` sends `refs/runs/<id>/head` to a bare remote under the branch name.
- [ ] **Step 1b: hardening tests (spec §10.10):** H1: a `run.bundle` that is a directory holding a
  repository, a symlink, a FIFO, or a file without a v2/v3 bundle header is refused, and only Loom's
  copy is ever passed to git. H2: `loom serve` refuses a host git older than 2.48; a bundle with a
  bad tree (an entry named `.git`) is refused by fsck. H6: the refspec takes only `refs/loom/head`
  and `refs/loom/snapshot` (a bundle with extra refs stores none of them); a snapshot whose parent
  isn't head, or a head that doesn't descend from base, is refused; `refs/runs/<id>/*` are deleted at
  finish; two fetches into one repository run one after the other. H5: the host git on bundle data
  runs with a memory and time cap.
- [ ] **Step 2–5:** FAIL, implement (all through `loom_run::git::command`), PASS, commit
  `feat(loom): Loom's own repository for each run's data (P05)`.

### Task C4: `RepoView` and the role checks on captured data

**Files:** `crates/loom-run/src/check/{mod,view,refiner,implementer,slicer,git}.rs`,
`crates/loom/src/verdict/{mod,captured}.rs`, `crates/loom/src/kit_cmd.rs`,
`crates/loom-run/tests/kit_checks.rs`, `crates/loom/tests/verdict.rs`. **ACs:** TU-05.1, TU-05.6.

- [ ] **Step 1: tests:** every existing role-check case runs against both views (one test body,
  two fixtures): clean vs dirty (snapshot ≠ head), a document committed vs changed after its commit,
  the slicer's added story paths (committed and untracked), dispatch counts from the log;
  `CapturedView`'s "pushed" asks `Remote::tip` and fails when GitHub's tip differs from head even
  if the clone's tracking ref says otherwise; a document blob over `max_document_bytes` is a
  failure naming the cap. The container's `loom kit check` and stop hook use `CloneView`.
- [ ] **Step 2–5:** FAIL, implement, PASS, commit `feat(run): role checks read a repository view (P05)`.

### Task C5: Approvals bound to content

**Files:** `crates/loom/src/decider_mcp.rs`, `crates/loom/src/decider_socket.rs`,
`crates/loom-core/src/decider/context.rs`, `crates/loom-store/migrations/<next>_approval_content.sql`,
`crates/loom-store/src/runs/decider_calls.rs`, `crates/loom/src/verdict/approvals.rs`,
`crates/loom/tests/support/stand_in.rs`, `crates/loom/tests/{decider_socket,verdict}.rs`.
**ACs:** TU-05.3.

- [ ] **Step 1: tests:** the shim's approval line carries the document's bytes and the latest
  builder-check answer; a document over 1 MiB or missing gets an error reply and is recorded; the
  socket stores Loom's own sha-256 of the bytes (a line carrying a different hash field is
  ignored) and hands the bytes to `Decider::approve`; `DeciderContext` has no clone path; the
  stand-in approves from the call's builder-check answer; the verdict passes when the snapshot's
  design and plan hash to approved hashes, and fails when either changed after its approval or was
  never approved (`// AC: TU-05.3`).
- [ ] **Step 1b (H9):** an approval is stored with its run, story, path and hash; the verdict compares
  it with the blob at **head**; an approval from another run or story doesn't count; the builder-check
  answer and the dispatch counts are stored and shown as the worker's claims, and no verdict rests on
  them alone.
- [ ] **Step 2–5:** FAIL, implement (remove `head_of`), PASS, commit
  `feat(loom): approvals are bound to the document's content (P05)`.

### Task C6: The verdict and the driver on captured data

**Files:** `crates/loom/src/verdict/{mod,rules}.rs`, `crates/loom/src/driver/{mod,prepare}.rs`,
`crates/loom/src/step/loom_section.rs`, `crates/loom/tests/{driver,verdict,steps}.rs`.
**ACs:** TU-05.2, TU-05.4.

- [ ] **Step 1: tests:** after the worker stops, the driver captures, fetches into the inspection
  repository, records `head_commit` from the checked manifest, and computes the verdict with
  `CapturedView`; R4 and R8 run on `Checkout::at(inspection repo)` with the run's refs and
  `refs/remotes/origin/<base>` (`// AC: TU-05.2`); the PR body's dispatch counts come from the
  capture's log; a failed capture makes the run `failed` with `capture: <what>` and uses the retry
  (`// AC: TU-05.4`); the run directory is removed after the capture unless `keep_run_dirs`.
- [ ] **Step 2–5:** FAIL, implement (the driver no longer forces `keep_run_dirs`), PASS, commit
  `feat(loom): the verdict reads only captured data (P05)`.

### Task C7: Pushes and the slicer's finish from Loom's repository

**Files:** `crates/loom/src/step/{finish_refiner,finish_slicer,remote}.rs`,
`crates/loom-gate/src/repo/export.rs` (onto `git::command`), `crates/loom/tests/steps.rs`.
**ACs:** TU-05.1, TU-05.6.

- [ ] **Step 1: tests:** a passed refiner and an escalated refiner's checkpoint are pushed from the
  inspection repository (`refs/runs/<id>/head:refs/heads/story/<key>`); the slicer's snapshot is
  exported (`export_tree`), keyed and checked there, committed in the inspection repository with a
  temporary index under Jann's identity with the `Loom-Run` trailer, refused when anything outside
  the epic's `tickets/` differs from the base, pushed and opened as a PR (`// AC: TU-05.6`); a
  missing capture → interrupted, as before; `fetch_from` no longer exists.
- [ ] **Step 1b: hardening tests (spec §10.10):** H4: a push Loom makes is refused, and the finish
  blocked with the paths named, when head doesn't descend from base, when the range has a merge
  commit, or when a path outside the role's list changed (refiner: its design and plan; slicer: the
  epic's `tickets/`); P03's mirror fetches with `fetch.fsckObjects`. H11: the slicer's commit is built
  with `hash-object -w --no-filters` and `update-index --index-info` from head, so an export with a
  `.gitattributes` setting `eol` or `ident` commits the bytes unchanged and no mode outside `tickets/`
  changes. H5: `export_tree` refuses a tree over its byte or entry cap (checked with
  `cat-file --batch-check` first) and streams its blobs.
- [ ] **Step 2–5:** FAIL, implement, PASS, commit `feat(loom): pushes and slicing from Loom's own repository (P05)`.

### Task C8: The guard, the source check, and `clone_git` removed

**Files:** `crates/loom-run/src/{git,jsonl,lib}.rs`, `crates/loom-run/src/clone_git.rs` (deleted),
`crates/loom-run/tests/clone_git.rs` (deleted; cases move to C9), `crates/loom/tests/no_host_git.rs`.
**ACs:** TU-05.1.

- [ ] **Step 1: tests:** `git::command` with a working directory or `-C` inside the registered runs
  root (also through a symlinked path) returns `GitError::WorkerClone`, outside it runs, and
  `UnstartedClone::git` still runs there before the start. H7: the guard also refuses `--git-dir`,
  `--work-tree`, a positional path, `-c include.path=` and a `file://` URL that resolve under the
  runs root, and `git::command` passes only an allowlist of environment variables (an inherited
  `GIT_DIR` or `GIT_CONFIG_COUNT` never reaches git);
  `jsonl::read` refuses the same root; the source check scans every `.rs` file of the workspace
  (excluding `target/`) and fails on any `Command::new` (std or tokio) outside an allowlist of modules that
  includes `crates/loom-run/src/git.rs`, `crates/loom/src/github.rs`, `crates/loom/src/capture_cmd.rs`
  and the Podman wrappers, each listed with why (H7).
- [ ] **Step 2–5:** FAIL, implement (register the runs root in `Runner::new`), PASS with the whole
  workspace's tests (any remaining host call on a clone now fails loudly), commit
  `feat(run): no host git on a worker's clone, enforced (P05)`.

### Task C9: The hostile clone, end to end

**Files:** `crates/loom/tests/hostile_clone.rs`, `crates/loom/tests/support/fake_worker/*`, READMEs
of `loom` and `loom-run`. **ACs:** TU-05.1, TU-05.2.

- [ ] **Step 1: the test** (Linux, Podman capturer, fake loop with a scripted implementer): the
  worker leaves a clone with `core.fsmonitor`, a `filter.<x>.clean`/`.smudge` with a matching
  `.gitattributes` line, `core.hooksPath` to a hook directory, an `include.path`,
  `objects/info/alternates`, a nested repository with its own hooks, `gpg.program` with
  `commit.gpgsign`, and symlinked logs plus a FIFO in `.git/loom/`. Each program writes a marker
  file under the test's host temp folder. The run is captured, judged (R4/R8 pass on its real
  commits), its PR body completed; afterwards no marker exists on the host (`// AC: TU-05.1`,
  `// AC: TU-05.2`).
- [ ] **Step 2–4:** run, fix what it shows, update the READMEs (the capture, the inspection
  repository, the guard), commit `test(loom): a hostile clone runs nothing on the host (P05)`.
- [ ] **Step 5:** run the full local gate, push to PR #50, add Part C's Rulings (spec §10.9) to the
  PR body, and watch the PR's checks until they finish; fix what fails.
