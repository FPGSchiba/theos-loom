# P07 · Merge pipeline and review check — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to
> implement this plan task-by-task, in a fresh session (`CLAUDE.md`). Steps use checkbox
> (`- [ ]`) syntax for tracking.

**Goal:** a story's PR goes from open to merged without anyone touching it: CI fix runs, a review
loop of fresh reviewers judged by the decider, Loom's three checks posted by the App, auto-merge or
`needs-jann`, R11 on a red default branch, and every merge in the review queue with its risk score.

**Architecture:** a new crate `loom-github` is the only path to GitHub (the App client moved from
`loom-gate`, P05's `gh` wrapper moved from `loom`, a REST layer with ETags, and a watcher that
turns polls into snapshots and events). A durable event bus in PostgreSQL (`events`, cursors, an
in-process doorbell) carries what happened; P05's reconciler stays the only decider and gains the
pipeline's rules and steps. Two new worker roles, `reviewer` and `fixer`, run through P05's driver.
`loom-notify` sends ntfy pushes.

**Tech Stack:** Rust (toolchain of `rust-toolchain.toml`, edition 2024); `reqwest` and
`jsonwebtoken` (App client, decision 0043); the `gh` CLI (service token, auto-merge); `sqlx`
(runtime queries, `PgListener`); `tokio` (`sync::watch`); `rmcp` (the shim's second tool); `serde`,
`schemars`, `globset`, `toml`, `thiserror`, `tracing`, `clap`, `time`; the `git` CLI through
`loom_run::git` and `loom_run::clone_git` (`git revert`, `git patch-id --stable`); dev: `wiremock`,
`tempfile`, P05's fake `gh`, fake worker and test stand-in.

**Spec:** `docs/specs/phases/P07-merge-pipeline.md` (approved by Jann, 22 Dec 2026). Read it whole
before Task 1: its rulings R-a to R-aa and §5.4 ("Fit with P05's code") bind every task. Decisions
0043, 0046, 0050–0055. P05's spec (`docs/specs/phases/P05-story-loop.md`) and P06's spec for the
interfaces this phase builds on.

**Before Task 1:**
1. P05 has merged to `main`, and this phase's spec PR (the spec, this plan, decisions 0050–0057,
   the umbrella's version 13, `docs/repo-contract.md`'s R6, `docs/gate.md` §6, `CLAUDE.md`'s stage
   order) has merged. Merge `origin/main` into this branch so `ac-trace` finds TU-07. If either
   hasn't merged, stop and ask Jann.
2. A throwaway PostgreSQL for the store tests: `LOOM_TEST_DATABASE_URL` set, or let
   `cargo xtask gate --only test` start one (`cargo xtask db`).
3. For Task 24 only: Jann has given the App **Actions: read** and set the sandbox component repo's
   branch protection (the setup guide of Task 24). Ask him when Task 24 starts.

---

## Files and areas P07 touches

Every task is in the phase PR except Task 2 (the kit fork PR on `FPGSchiba/bmad-method`, waits for
Jann). No task touches a protected path of theos-loom; the root `Cargo.toml` changes only in
`[workspace]` `members` and `[workspace.dependencies]`, never `[workspace.lints]`. **If `cargo deny`
refuses a new dependency, stop and ask Jann** (`deny.toml` is protected).

| Area | Paths | Tasks |
|---|---|---|
| Kit fork | `overlay/{reviewer,fixer}.md`, `hooks/**`, manifest, README (repo `bmad-method`) | 2 |
| Workspace | `Cargo.toml` (`members`, `[workspace.dependencies]`), `Cargo.lock` | 3, 4, 19 |
| GitHub layer | `crates/loom-github/**` (new) | 3, 4, 5, 8, 24 |
| Gate library | `crates/loom-gate/**` (imports from `loom-github`; R6's exact revert) | 3, 21 |
| Notifier | `crates/loom-notify/**` (new) | 19 |
| Core | `crates/loom-core/src/{event.rs,risk.rs,component.rs}`, `crates/loom-core/src/decider/**`, `crates/loom-core/src/kit/{role.rs,brief.rs}`, `crates/loom-core/src/reconcile/**` | 6, 10, 11, 14 |
| Plan model | `crates/loom-plan/src/model/{ticket_common.rs,component_toml.rs}`, `crates/loom-plan/src/{copy.rs,brief.rs}`, `crates/loom-plan/schemas/**` | 9, 11 |
| Store | `crates/loom-store/migrations/<next>_*.sql`, `crates/loom-store/src/{events,github,merge}/**`, `crates/loom-store/src/state/apply.rs`, `crates/loom-store/src/runs/**` | 6, 8, 11, 12, 13 |
| Run | `crates/loom-run/src/check/**`, `crates/loom-run/src/hook/**` | 4, 11 |
| Server and CLI | `crates/loom/src/{bus,watch_task,approve_cmd.rs,config.rs,serve.rs,decider_socket.rs,decider_mcp.rs,github.rs,facts/**,step/**,verdict/**,state_sync/**,driver/**}`, `crates/loom/tests/**` | 4, 7, 8, 11, 12, 14–23 |
| Trial | `docs/trial/P07-merge-pipeline.md` | 25 |

Paths named after P05's code are as of `phase/P05-story-loop` `92e3097`; Task 1 confirms them on
`main`.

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
  never edits Jann's planning files, except the spine changes of P21's rules, merged as PRs that
  land in his review queue (§3.2). Moves Jann makes on the board are his own edits (§3.2).
- **T12** Every AC below has at least one test tagged with its id. Loom's own repo meets the
  repo contract (§6.2), with theos-editor's gate as the model.
- **T13** The engineering directives of theos-editor's `CLAUDE.md` (maintainability first, use
  what exists, change the approach when fixes keep leaking, the gate is not a fortress) apply to
  Loom's own build.
- **T14** New models and new versions of the Claude Code CLI keep working without a code change
  or a new release of Loom. Model names and prices are data, loaded while Loom runs (a public
  price list, with Loom's config overriding it). Every run uses the latest CLI and records the
  version it used (decision 0016).

## Acceptance criteria (umbrella §9 P07, verbatim)

**TU-07 Safe merge**
- TU-07.1 After CI is green, a fresh reviewer run reviews the PR against the story, the
  directives and the vision. Every finding is judged: it goes to the worker to fix, or it is
  ruled not worth fixing, with the reason. The loop repeats with a new reviewer until one reports
  nothing worth fixing. After 5 rounds, one last fix and a targeted review end the loop as best
  effort, and the PR lists its open findings.
- TU-07.2 Only the Loom GitHub App posts `loom-review`, `loom-contract` and `loom-approval`.
  Branch protection requires them from the App. A check or status with the same name posted with
  a worker's token doesn't satisfy the requirement (verified against a sandbox repo).
- TU-07.3 A PR without protected paths is enabled for auto-merge and merges on green. A PR with
  protected paths gets `needs-jann` and waits.
- TU-07.4 A red default branch after a merge triggers R11 within one poll interval.
- TU-07.5 Every merge is added to the review queue with its risk score.
- TU-07.6 A PR whose checks fail gets a fix run with the failing check's log, and its review loop
  starts only once CI is green. A check that fails the same way on the default branch is not the
  PR's: Loom opens one fix for the default branch, holds the affected PRs without counting it
  against them, and reruns their checks after the fix merges.

## Review Focus

Inputs the spec implies but no AC names; each has its test in the owning task.

1. **A PR force-pushed or closed and reopened by Jann while a review round runs.** The round's
   result is for an old head: its findings are stored, but no fixer starts and `loom-review` is
   posted only on the current head, which starts its own round. Test in Task 17.
2. **GitHub answers 5xx, 403 secondary rate limit, or times out mid-poll.** The watcher keeps the
   old snapshot, appends nothing for that repo, records `GithubRateLimited` or the error, and the
   next poll catches up; no half-written snapshot. Tests in Tasks 5 and 8.
3. **A check that never concludes** (a stuck CI job): the PR stays "CI pending", no review starts,
   and after `ci_pending_max` (config, default 2 h) the story is `blocked` with the check named,
   never green by default. Test in Task 16.
4. **Two stories' PRs merge in the same poll**, the second one turning the default branch red:
   R11 targets the commit whose parent was green (the second), both merges enter the review queue
   once. Test in Task 19.
5. **A finding without a file or line** (a design-level finding): stored, judged and listed like the
   others; the fixer's brief carries it as text. Test in Task 12.

---

## Shared vocabulary (the types tasks hand to each other)

`loom-github` (Tasks 3–5, 8):

```rust
pub struct RepoId { pub owner: String, pub name: String }                 // moved from loom-gate
pub enum GithubError { KeyFile{..}, Env{..}, Transport{..}, NotInstalled{..}, Api{..}, RateLimited { resets_at: OffsetDateTime }, Fake(String) }
pub struct AppClient;                                                      // moved: auth, installation tokens
pub struct ServiceClient;                                                  // P05's Gh, moved; token from an env var name
pub struct CheckRunPost { pub name: String, pub head_sha: String, pub state: CheckState, pub title: String, pub summary: String }
pub enum CheckState { InProgress, Success, Failure }                      // replaces P06's `success: bool`
pub trait GithubReader, CheckPoster;                                       // moved from loom-gate::ports, same methods
pub trait PrWriter: Send + Sync {                                          // service token
    fn enable_auto_merge(&self, repo: &RepoId, pr: u64) -> BoxFuture<'_, Result<(), GithubError>>;   // gh pr merge --auto --squash
    fn add_label(&self, repo: &RepoId, pr: u64, label: &str) -> BoxFuture<'_, Result<(), GithubError>>;
    fn update_branch(&self, repo: &RepoId, pr: u64, expected_head: &str) -> BoxFuture<'_, Result<UpdateOutcome, GithubError>>;
    fn rerun_check(&self, repo: &RepoId, run_id: u64) -> BoxFuture<'_, Result<(), GithubError>>;
    fn comment(&self, repo: &RepoId, pr: u64, body: &str) -> BoxFuture<'_, Result<(), GithubError>>;
}
pub enum UpdateOutcome { Updated, Conflict, AlreadyCurrent }
pub struct RepoSnapshot { pub repo: RepoId, pub prs: Vec<PrSnapshot>, pub default_branch: BranchSnapshot }
pub struct PrSnapshot { pub number: u64, pub state: PrState, pub head_sha: String, pub base_sha: String, pub base_ref: String,
                        pub labels: Vec<String>, pub draft: bool, pub auto_merge: bool, pub mergeable: Mergeable, pub checks: Vec<CheckFact>,
                        pub merge_sha: Option<String> }
pub enum PrState { Open, Merged, Closed }  pub enum Mergeable { Clean, Dirty, Blocked, Behind, Unknown }
pub struct CheckFact { pub name: String, pub job: Option<String>, pub app_id: Option<u64>, pub suite_id: u64, pub attempt: u32,
                       pub status: String, pub conclusion: Option<String>, pub run_id: Option<u64>, pub job_id: Option<u64>, pub started_at: OffsetDateTime }
pub struct BranchSnapshot { pub branch: String, pub head: String, pub commits: Vec<CommitFact> }   // commits since the last poll, oldest first
pub struct CommitFact { pub sha: String, pub parent: String, pub pr: Option<u64>, pub checks: Vec<CheckFact> }
pub fn diff(old: Option<&RepoSnapshot>, new: &RepoSnapshot) -> Vec<loom_core::event::Event>;      // pure
pub fn ci_verdict(checks: &[CheckFact], required: &[RequiredCheck], loom_app: u64) -> CiVerdict;   // pure
pub enum CiVerdict { Pending, Green, Red { failed: Vec<CheckFact> } }    // Loom's three checks never count
```

`loom-core` (Tasks 6, 10, 14):

```rust
pub mod event { pub struct Subject { pub project: String, pub component: Option<String>, pub repo: Option<String>,
                                      pub pr: Option<u64>, pub item: Option<String>, pub run: Option<RunId> }
                #[serde(tag = "kind", rename_all = "kebab-case")]
                pub enum Event { PrOpened{..}, PrHeadMoved{..}, ChecksConcluded{..}, PrMerged{ sha }, PrClosed, LabelsChanged{..},
                                 DefaultBranchCommit{ sha, ci }, GithubRateLimited{ resets_at }, StateMoved{ state_event_id },
                                 RunStarted{ role }, RunEnded{ cause }, ClaudeRateLimited{ resets_at }, ClaudeAuthFailed,
                                 ApprovalRecorded{ head_sha } }
                pub struct NewEvent { pub source: &'static str, pub subject: Subject, pub event: Event, pub key: String } }
pub mod risk { pub struct RiskInput { pub lines_changed: u64, pub sensitive: Vec<String>, pub protected: Vec<String>,
                                      pub best_effort_open: Option<u32>, pub fix_rounds: u32, pub main_fix_or_revert: bool }
               pub struct Risk { pub score: u32, pub reasons: Vec<String> }  pub fn score(input: &RiskInput) -> Risk; }
// decider (widened)
pub struct Finding { pub id: FindingId, pub severity: Severity, pub title: String, pub file: Option<String>, pub line: Option<u32>,
                     pub evidence: String, pub fix: String }
pub enum Severity { Critical, Important, Minor }
pub enum Judgement { Fix { finding: FindingId }, Rule { finding: FindingId, reason: String } }
pub struct RedMain { pub repo: String, pub sha: String, pub pr: Option<u64>, pub failed: Vec<String> }
pub enum RedMainVerdict { Revert, Fix { why: String } }
fn judge_findings<'a>(&'a self, findings: &'a [Finding], ctx: &'a DeciderContext) -> BoxFuture<'a, Result<Vec<Judgement>, DeciderError>>;
fn red_main<'a>(&'a self, red: &'a RedMain, ctx: &'a DeciderContext) -> BoxFuture<'a, Result<RedMainVerdict, DeciderError>>;
pub enum Role { Slicer, Refiner, Implementer, Reviewer, Fixer }
```

`loom-store` (Tasks 6, 8, 12, 13):

```rust
pub struct EventStore;  fn append(&self, tx: &mut Tx, e: &NewEvent) -> Result<Option<i64>, StoreError>;  // None: key existed
                        fn read_after(&self, reader: &str, limit: u32) -> Result<Vec<StoredEvent>, StoreError>;
                        fn advance(&self, tx: &mut Tx, reader: &str, seq: i64) -> Result<(), StoreError>;
                        fn prune(&self, older_than: Duration) -> Result<u64, StoreError>;   // never above min(cursor)
pub struct GithubStore; // snapshots, ETags: load(repo) -> Option<RepoSnapshot>, save(tx, &RepoSnapshot), etag(url), set_etag(url, etag)
pub struct MergeStore;  // review_rounds, review_findings, approvals, held_prs, review_queue, r11_actions, service_prs
```

`Tx` is P02's transaction type, made public as `loom_store::Tx` in Task 6.

---

### Task 1: Check P05's interfaces on `main`

**Files:** Modify: `docs/plans/P07-merge-pipeline.md` (the table below, filled in).

**Interfaces:** Consumes: `main` after P05's merge. Produces: the confirmed names every later task
uses.

- [ ] **Step 1:** For each row, find the item on `main` and write what you found (path and name):

| P07 relies on (spec §5.4) | Expected (P05 branch `92e3097`) | Found on `main` |
|---|---|---|
| `Decider` trait, 5 methods, no default bodies; impls `StandIn`, `Failing`, `Escalating`, `Custom` | `loom-core/src/decider/mod.rs`; `crates/loom/tests/support/stand_in.rs`, `tests/decider_socket.rs`, `tests/driver.rs`, `tests/steps.rs` | |
| `Facts`, `ItemFacts`, `PrFact`, `Step`, `next_steps`, rule `in_review` | `loom-core/src/reconcile/{facts.rs,step.rs,mod.rs,rules/story.rs}` | |
| Step dispatch, one `match` | `crates/loom/src/step/mod.rs` | |
| `story_prs` table and API (`pr`, `pr_for`, `prs_of`, `pr_state`) | `loom-store` migration `0004_runs.sql`, `src/runs/prs.rs` | |
| `PollPr` step and `step/pr_state.rs` | `crates/loom/src/step/pr_state.rs` | |
| `Gh` wrapper; `loom_run::check::{PrView, PR_JSON_FIELDS}`; `verdict::PrView` | `crates/loom/src/github.rs`; `loom-run/src/check/`; `crates/loom/src/verdict/` | |
| `Role` and its exhaustive matches; `runs.role` check constraint; `RoleCaps` | `loom-core/src/kit/role.rs`; `step/{deps,start,finish,retry}.rs`; `verdict/mod.rs`; `loom-run/src/check/mod.rs` | |
| Shim and socket: `Request`, `Served::handle`, `DeciderCall` | `crates/loom/src/{decider_mcp.rs,decider_socket.rs}`, `loom-store/src/runs/mod.rs` | |
| `StateStore::apply` and its transaction; `RunStore::end` | `loom-store/src/state/apply.rs`, `loom-store/src/runs/record.rs` | |
| `Server::run`, `assemble`; config `Raw`, `AuditSection` | `crates/loom/src/{serve.rs,config.rs}` | |
| Fake `gh`, fake worker, `loom_section`, `max_runs`, `clone_git::in_clone`, `Remote`, `StepDeps` | `crates/loom/tests/support/`, `step/{loom_section,remote,deps}.rs`, `facts/runs.rs`, `loom-run/src/clone_git.rs` | |

- [ ] **Step 2:** A name or path that differs: replace it in this plan's later tasks (search and
  replace), and note it under "Rulings made while implementing" at the end. **A capability that is
  missing or behaves differently from the spec's §5.4: stop and ask Jann** before any other task.
- [ ] **Step 3:** Commit `docs(plan): P05's interfaces as found on main (P07)` (`Phase: P07`).

### Task 2: Kit 1.3.0: the reviewer and fixer overlays (fork PR)

**Files (repo `FPGSchiba/bmad-method`, branch `loom/kit-1.3.0`):** Create `overlay/reviewer.md`,
`overlay/fixer.md`; Modify `hooks/hooks.json`, the stop hook's role table, the manifest (version
`1.3.0`), `README.md` (change list).

**Interfaces:** Produces: role names `reviewer`, `fixer` (the brief's `role`); the tool name
`mcp__loom__report_findings`.

- [ ] **Step 1:** Write `overlay/reviewer.md` to spec §5.2: base it on the kit's copy of
  superpowers' `requesting-code-review` reviewer prompt; read only; review against the story (when
  the brief has one), the directives and the vision; report with `mcp__loom__report_findings`
  exactly once, `clean: true` when nothing is worth fixing; raise a finding the brief lists as ruled
  only with new evidence; a targeted review looks only at the brief's scope.
- [ ] **Step 2:** Write `overlay/fixer.md` to spec §5.2: fix exactly the brief's failing checks,
  findings or conflict; `test-driven-development`, `verification-before-completion`; commit and push
  to the PR's branch; never open a PR, never weaken a check; end with one line per finding to fix:
  `Fixed <id>: <commit>` or `Not fixed <id>: <reason>`; a fix that needs a design change goes to
  `ask_decider`.
- [ ] **Step 3:** Hooks: the stop hook's checks for `reviewer` (tree unchanged, nothing pushed, one
  `report_findings` call) and `fixer` (clean tree, pushed, no PR opened); the `pre-tool-use` deny of
  `Edit|Write|NotebookEdit` for `reviewer`. Run the kit's own tests (`uv run pytest`) → PASS.
- [ ] **Step 4:** Version `1.3.0`, README change list. Commit
  `feat(kit): reviewer and fixer roles (kit 1.3.0)`, push, open the PR on the fork. It waits for
  Jann; P07's PR pins `loom/kit-1.3.0` until the tag `kit-v1.3.0` exists (P04's pattern).

### Task 3: The `loom-github` crate, with the App client moved in

**Files:**
- Create: `crates/loom-github/{Cargo.toml,README.md}`, `crates/loom-github/src/{lib.rs,error.rs,ports.rs,repo.rs}`
- Move: `crates/loom-gate/src/github/**` → `crates/loom-github/src/app/**`; from
  `crates/loom-gate/src/ports.rs` the GitHub fact types (`RepoSettings`, `RequiredCheck`,
  `Protection`, `CheckRunFact`, `GithubFacts`, `PullRequestFacts`, `CheckRunPost`), `GithubError`,
  `GithubReader`, `CheckPoster`, `BoxFuture`; `crates/loom-gate/src/repo/` `RepoId`
- Move: `crates/loom-gate/README.md`'s "Setting up the Loom GitHub App" → `crates/loom-github/README.md`
- Move: `crates/loom-gate/tests/app_live.rs` → `crates/loom-github/tests/app_live.rs`
- Modify: every `use` in `loom-gate` and `loom` of the moved items; `Cargo.toml` `members`

**Interfaces:** Produces: `loom_github::{RepoId, GithubError, AppClient, AppConfig, GithubReader,
CheckPoster, CheckRunPost, …}` with P06's signatures unchanged, except `CheckRunPost.success: bool`
→ `state: CheckState` (`InProgress`, `Success`, `Failure`); `contract::to_check_run` maps the
report's verdict to `Success`/`Failure`. `loom-github` depends on `loom-core` only. The fakes move
with the ports, behind `loom-github`'s `testing` feature.

- [ ] **Step 1:** Add the crate, move the code with `git mv` (history kept), fix imports. No
  re-exports from `loom-gate`: callers import from `loom-github`.
- [ ] **Step 2:** Write the failing test `check_state_in_progress_is_posted_without_conclusion`
  (`wiremock`: `status: "in_progress"` and no `conclusion` in the body) and
  `no_crate_but_loom_github_uses_reqwest_for_github` (`// AC: TU-07.2`): runs `cargo metadata`,
  asserts `reqwest` is a normal dependency only of `loom-github`, `loom-notify` and `loom-run`
  (prices), and that no crate except `loom-github` has a source file calling `api.github.com`.
- [ ] **Step 3:** Implement `CheckState`; run `cargo nextest run -p loom-github -p loom-gate -p loom`
  → every existing P06 and P05 test still passes unchanged in meaning.
- [ ] **Step 4:** Commit `refactor(github): the loom-github crate with the App client (P07)` (`Phase: P07`).

### Task 4: P05's `gh` wrapper moves into `loom-github`

**Files:**
- Move: `crates/loom/src/github.rs` → `crates/loom-github/src/service/{mod.rs,pr.rs}` (`Gh` becomes
  `ServiceClient`); `loom_run::check::{PrView, PR_JSON_FIELDS}` → `crates/loom-github/src/service/view.rs`
- Modify: `crates/loom-run/Cargo.toml` and `src/check/**` (import `PrView` from `loom-github`);
  `crates/loom/src/verdict/` (the `verdict::PrView` impl becomes a thin adapter over
  `loom_github::service::PrView`); `crates/loom/src/step/deps.rs` (`StepDeps.gh: Arc<ServiceClient>`);
  `crates/loom/src/serve.rs`

**Interfaces:** Consumes: Task 3. Produces: `loom_github::ServiceClient` with P05's methods
(`create`, `view`, `find`, `merge_commit`, `edit_body`, `close`, `merge_squash`) unchanged, plus
`PrWriter` (Task 5).

- [ ] **Step 1:** Move with `git mv`; adapt imports; `loom-run` depends on `loom-github`.
- [ ] **Step 2:** Run P05's whole suite (`cargo nextest run -p loom -p loom-run`) → PASS unchanged.
- [ ] **Step 3:** Commit `refactor(github): P05's gh wrapper in loom-github (P07)` (`Phase: P07`).

### Task 5: The REST layer: ETags, pagination, rate limits, and the writes

**Files:** Create `crates/loom-github/src/rest/{mod.rs,conditional.rs,paginate.rs,limits.rs}`,
`crates/loom-github/src/{logs.rs,files.rs,writer.rs}`; Test `crates/loom-github/tests/{rest.rs,writer.rs}`.

**Interfaces:** Consumes: Task 3's `AppClient` (installation token), Task 4's `ServiceClient`.
Produces:

```rust
pub trait EtagCache: Send + Sync { fn get(&self, url: &str) -> Option<String>; fn put(&self, url: &str, etag: &str); }
pub enum Fetched<T> { Fresh(T), NotModified }
impl AppClient { pub async fn get_conditional<T: DeserializeOwned>(&self, repo: &RepoId, route: &str, cache: &dyn EtagCache)
                     -> Result<Fetched<Vec<T>>, GithubError>;          // follows Link rel="next"
                 pub async fn job_log_tail(&self, repo: &RepoId, job_id: u64, lines: usize) -> Result<String, GithubError>;
                 pub async fn check_output(&self, repo: &RepoId, check_run_id: u64) -> Result<String, GithubError>;
                 pub async fn pr_files(&self, repo: &RepoId, pr: u64) -> Result<Vec<PrFile>, GithubError>; }  // PrFile { path, additions, deletions }
impl PrWriter for ServiceClient { .. }   // gh pr merge --auto --squash; REST for labels, update-branch, reruns, comments
```

- [ ] **Step 1: Write the failing tests** (`wiremock`): `sends_if_none_match_and_maps_304`,
  `stores_new_etag_on_200`, `follows_link_next_pages`, `primary_rate_limit_maps_to_rate_limited`
  (`403` with `x-ratelimit-remaining: 0` → `RateLimited { resets_at }` from `x-ratelimit-reset`),
  `secondary_rate_limit_uses_retry_after`, `server_error_is_transport_not_panic` (Review Focus 2),
  `job_log_follows_redirect_and_keeps_tail` (a 302 to a second mock; 1000 lines → the last 400),
  `update_branch_sends_expected_head_and_maps_422_to_conflict`, `rerun_posts_to_the_run`,
  `add_label_posts_to_issue_labels`. `enable_auto_merge_calls_gh_merge_auto_squash` uses P05's fake
  `gh` (extend it to record `pr merge --auto --squash`).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(github): conditional requests, logs, files and the service writes (P07)` (`Phase: P07`).

### Task 6: The event bus in the store

**Files:** Create `crates/loom-core/src/event.rs`, `crates/loom-store/migrations/<next>_events.sql`,
`crates/loom-store/src/events/{mod.rs,append.rs,read.rs,prune.rs}`; Modify
`crates/loom-store/src/state/apply.rs` (`apply_in`), `crates/loom-store/src/runs/record.rs`
(`end_in`, `start_in`), `crates/loom-store/src/lib.rs` (`pub type Tx`); Test
`crates/loom-store/tests/events.rs`.

**Interfaces:** Produces `loom_core::event::{Event, Subject, NewEvent}`, `EventStore` (shared
vocabulary). `StateStore::apply` calls `apply_in` and appends `StateMoved { state_event_id }` in the
same transaction; `RunStore::end` calls `end_in` and appends `RunEnded`; run start appends
`RunStarted`; recording P03's typed rate-limit and authentication events appends
`ClaudeRateLimited` and `ClaudeAuthFailed` (test `claude_rate_limit_appends_an_event`).

`append` (spec R-b): `INSERT … ON CONFLICT (key) DO NOTHING`, preceded as the transaction's last
statement before the insert by `SELECT pg_advisory_xact_lock(<constant>)`, after any `FOR UPDATE`
the caller took. `read_after` returns `seq > cursor` in order.

- [ ] **Step 1: Write the failing tests** (throwaway PostgreSQL): `concurrent_appends_commit_in_seq_order`
  (two tasks, the first holds its transaction open after appending; a reader that reads between
  never sees the second's row before the first's), `same_key_appends_once`,
  `reader_resumes_from_its_cursor_after_restart` (new `EventStore` on the same database),
  `advance_in_the_effects_transaction_rolls_back_together`, `prune_keeps_events_above_lowest_cursor`,
  `state_move_appends_state_moved_in_the_same_transaction` (a failing apply leaves no event),
  `run_end_appends_run_ended`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS; P02's and P05's store tests
  still pass.
- [ ] **Step 5:** Commit `feat(store): the event bus log and cursors (P07)` (`Phase: P07`).

### Task 7: The doorbell, the CLI bridge and the pruning job

**Files:** Create `crates/loom/src/bus/{mod.rs,doorbell.rs,bridge.rs,prune.rs}`; Modify
`crates/loom/src/serve.rs` (assemble the bus; readers get a `Doorbell` receiver); Test
`crates/loom/tests/bus.rs`.

**Interfaces:** Produces `pub struct Bus { pub fn ring(&self); pub fn subscribe(&self) ->
watch::Receiver<u64> }`; `pub async fn bridge(pool, bus)` (`PgListener` on `loom_events` → `ring`);
`pub fn notify_from_cli(tx)` (`NOTIFY loom_events` in the CLI's append transaction);
`pub async fn prune_daily(store, clock)` (30 days, spec R-b). The reconciler's loop waits on
`subscribe()` or its timer, whichever first.

- [ ] **Step 1: Write the failing tests:** `append_rings_the_doorbell`, `cli_notify_wakes_the_server`
  (a separate pool appends and notifies; the server's receiver changes within 2 s),
  `reconciler_wakes_on_ring_before_its_tick` (paused clock), `prune_runs_once_a_day`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(cli): the bus doorbell and the CLI bridge (P07)` (`Phase: P07`).

### Task 8: Snapshots and the watcher

**Files:** Create `crates/loom-github/src/watch/{mod.rs,poll.rs,diff.rs,ci.rs}`,
`crates/loom-store/migrations/<next>_github.sql` (`gh_prs`, `gh_checks`, `gh_commits`, `gh_etags`),
`crates/loom-store/src/github/**`, `crates/loom/src/watch_task.rs`; Modify P05's
`crates/loom/src/step/{mod.rs,pr_state.rs}` (remove `PollPr` and its module), `crates/loom-core/src/reconcile/rules/story.rs`
(`in_review` reads `story_prs.state`), `crates/loom/src/facts/prs.rs`; Test
`crates/loom-github/tests/watch.rs`, `crates/loom/tests/watch_task.rs`.

**Interfaces:** Consumes Tasks 5–7. Produces `poll(app, repo, last: Option<&RepoSnapshot>, etags)
-> Result<RepoSnapshot, GithubError>` (spec R-a: open PRs; `GET /pulls/{n}` for each PR that left
the open list; `GET /compare/{last}...{head}` for the default branch and the checks of each new
commit), `diff`, `ci_verdict` (shared vocabulary). `watch_task` polls every watched repo (the
planning repo and every component repo) each `poll_interval`, saves the snapshot and appends the
diff's events in one transaction, writes `story_prs.state` for PRs it links to a story, and rings
the bus. `mergeable` changes to or from `Unknown` produce no event (spec §3).

- [ ] **Step 1: Write the failing tests** (pure, `loom-github`): `diff_pr_opened`,
  `diff_head_moved`, `diff_checks_concluded_green_and_red`, `diff_pr_merged_between_polls_from_pulls_n`,
  `diff_closed`, `diff_labels`, `diff_default_branch_red_then_green_keeps_both_commits`,
  `diff_unknown_mergeable_is_silent`, `flaky_rerun_second_red_is_a_new_key` (suite id and attempt in
  the key), `ci_verdict_ignores_loom_checks`, `ci_verdict_pending_until_all_required_conclude`,
  `ci_verdict_neutral_and_skipped_count_as_pass`.
  (Store and task) `poll_error_keeps_old_snapshot_and_appends_nothing` (Review Focus 2),
  `pr_opened_and_merged_while_down_found_through_default_branch`,
  `slicing_pr_in_review_mode_still_moves_epic_active` (P05's TU-05.6 path, now via the watcher),
  `etag_304_saves_no_new_snapshot`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS, including P05's TU-05 tests.
- [ ] **Step 5:** Commit `feat(github): the watcher and its snapshots (P07)` (`Phase: P07`).

### Task 9: `origin: main-fix` and `sensitive_paths` in `loom-plan`

**Files:** Modify `crates/loom-plan/src/model/{ticket_common.rs,component_toml.rs}`, the schema
generation and `crates/loom-plan/schemas/**`; Test `crates/loom-plan/tests/{model.rs,schema.rs}`.

**Interfaces:** Produces `Origin::MainFix` (wire `main-fix`), `ComponentToml.sensitive_paths:
Vec<String>` (globs, validated like `forbidden_paths`, `#[serde(default)]`).

- [ ] **Step 1: Write the failing tests:** `origin_main_fix_parses_and_round_trips`,
  `bug_story_with_origin_main_fix_passes_plan_check`, `sensitive_paths_parse_and_bad_glob_names_the_key`,
  `schema_has_main_fix_and_sensitive_paths`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(plan): main-fix stories and sensitive paths (P07)` (`Phase: P07`).

### Task 10: The decider widened, the risk score, the red-main pause

**Files:** Modify `crates/loom-core/src/decider/{mod.rs,verdict.rs}`, the four test deciders (Task
1's table), `crates/loom-core/src/component.rs`; Create `crates/loom-core/src/risk.rs`; Test unit
tests next to the code.

**Interfaces:** Produces `Finding`, `Severity`, `Judgement`, `RedMain`, `RedMainVerdict`,
`judge_findings`, `red_main`, `risk::score` (shared vocabulary). The stand-in: `Critical` and
`Important` → `Fix`, `Minor` → `Rule { reason: "minor: changes no behaviour" }`; `red_main` →
`Revert`, unless built with `red_main_fix(true)` → `Fix { why: "stand-in: sure" }`.
`may_start(Paused { RedMain }, MainFix)` is true (spec R-y); `RunPurpose` gains `MainFix`.

Risk weights (spec R-n), constants in `risk.rs`: size `min(lines/100, 5)`; sensitive 5; protected 3;
best effort `4 + open`; fix rounds `rounds - 1`; main-fix or revert 2. Reasons, one per counted part:
`"size: <n> lines"`, `"touched sensitive paths: <a>, <b>"`, `"touched protected paths: …"`,
`"review ended as best effort with <n> open findings"`, `"<n> fix rounds"`, `"a revert"` / `"a
main-fix"`.

- [ ] **Step 1: Write the failing tests:** `stand_in_fixes_important_and_rules_minor_with_reason`,
  `stand_in_red_main_reverts_by_default`, `risk_each_part_scores_and_names_its_reason` (one case per
  part, `// AC: TU-07.5`), `risk_size_caps_at_five`, `may_start_admits_main_fix_under_red_main`,
  `may_start_refuses_other_stories_under_red_main`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(core): findings, red main and the risk score (P07)` (`Phase: P07`).

### Task 11: The `reviewer` and `fixer` roles

**Files:** Modify `crates/loom-core/src/kit/{role.rs,brief.rs}`, `crates/loom-plan/src/{copy.rs,brief.rs}`,
`crates/loom-store/migrations/<next>_roles.sql` (widen `runs.role`), P05's `step/{deps,start,finish,retry}.rs`,
`verdict/`, `crates/loom-run/src/check/` (new `reviewer.rs`, `fixer.rs`), `crates/loom-run/src/hook/stop.rs`,
`driver/prepare.rs`, `crates/loom/tests/support/fake_worker/` (new `reviewer.rs`, `fixer.rs`);
Test `crates/loom/tests/roles.rs`, unit tests.

**Interfaces:** Produces `Role::{Reviewer, Fixer}`; `Brief` fields `pr: Option<PrBrief { number,
base_sha, head_sha, branch }>`, `review: Option<ReviewBrief { round, ruled: Vec<(String, String)>,
scope: Option<Vec<String>> }>`, `fix: Option<FixBrief::{Checks(Vec<FailedCheck { name, job, log }>),
Findings(Vec<Finding>), Conflict { base: String }}>`; `start` takes `working_state: Option<…>` (none
for the new roles); their clone checks out the PR's head branch; `finish` for both opens no PR;
`RoleCaps` gains `reviewer` and `fixer` keys. Planning copy: reviewer = story (if any), epic,
directives, vision; fixer = story and directives (spec R-e, R-f). Reviewer runs pass
`--disallowedTools Edit Write NotebookEdit` beside `WORKER_DISALLOWED_TOOLS`.

Verdicts (spec R-e, R-f): reviewer fails when the tree changed, a push happened, or
`report_findings` was called other than once; fixer fails unless clean, pushed, R8 on its new
commits, no PR opened, and (for findings) one `Fixed`/`Not fixed` line per finding to fix.

- [ ] **Step 1: Write the failing tests:** `role_round_trips_reviewer_and_fixer`,
  `reviewer_copy_has_story_epic_directives_vision`, `reviewer_copy_without_story_has_directives_vision`,
  `fixer_copy_has_story_and_directives`, `reviewer_run_moves_no_story_state`,
  `reviewer_verdict_fails_when_it_wrote`, `reviewer_verdict_fails_without_one_report`,
  `fixer_verdict_fails_when_it_opened_a_pr`, `fixer_verdict_fails_when_a_finding_has_no_line`,
  `fixer_pushes_to_pr_branch_with_r8_trailers` (fake worker, local bare remote),
  `reviewer_and_fixer_count_against_max_runs`, `migration_accepts_new_roles`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(run): the reviewer and fixer roles (P07)` (`Phase: P07`).

### Task 12: `report_findings` in the shim

**Files:** Modify `crates/loom/src/{decider_mcp.rs,decider_socket.rs}`, `crates/loom-store/src/runs/mod.rs`;
Create `crates/loom-store/src/merge/findings.rs`; Test `crates/loom/tests/decider_socket.rs`.

**Interfaces:** The socket's `Request` becomes `enum Request { Ask { ask: AskDecider }, ReportFindings
{ report: FindingsReport } }` (`#[serde(tag = "type")]`, `deny_unknown_fields`); `FindingsReport {
clean: bool, findings: Vec<ReportedFinding { severity, title, file: Option<String>, line:
Option<u32>, evidence, fix }> }`; the server stores them in `review_findings` (run, round, seq,
fields) and replies `{ "recorded": n }`. The shim appends each report to `.git/loom/findings.jsonl`.

- [ ] **Step 1: Write the failing tests:** `report_findings_reaches_the_socket_and_is_stored`,
  `finding_without_file_or_line_is_stored` (Review Focus 5), `unknown_request_type_is_refused`,
  `ask_decider_still_works_unchanged`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(cli): report_findings for the reviewer (P07)` (`Phase: P07`).

### Task 13: The merge pipeline's tables

**Files:** Create `crates/loom-store/migrations/<next>_merge.sql`,
`crates/loom-store/src/merge/{mod.rs,rounds.rs,approvals.rs,held.rs,queue.rs,r11.rs,service_prs.rs}`;
Test `crates/loom-store/tests/merge.rs`.

**Interfaces:** `MergeStore` with: `review_rounds` (repo, pr, round, kind `full|targeted|story_less`,
head SHA, reviewer run, outcome `clean|fixes|best_effort|pending`); judgements on `review_findings`
(`judgement`, `reason`); `approvals` (repo, pr, head SHA, actor, at, `carried_from`); `held_prs`
(repo, pr, check, story key or R11 action id, held at, released at); `review_queue` (spec R-n
columns, merge SHA unique); `r11_actions` (repo, red SHA unique, verdict, revert PR or story key,
notified at); `service_prs` (spec R-v). Every insert that a step may repeat is keyed (`ON CONFLICT DO
NOTHING`).

- [ ] **Step 1: Write the failing tests:** `queue_insert_twice_adds_one_row` (`// AC: TU-07.5`),
  `approval_is_for_one_head`, `approval_carried_records_its_source`, `r11_action_once_per_sha`,
  `held_pr_released_once`, `round_count_is_per_pr_across_heads` (spec R-aa).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(store): the merge pipeline's records (P07)` (`Phase: P07`).

### Task 14: Facts and rules of the pipeline

**Files:** Modify `crates/loom-core/src/reconcile/{facts.rs,step.rs,rules/story.rs,rules/mod.rs}`;
Create `crates/loom-core/src/reconcile/rules/{repo.rs,merge.rs}`, `crates/loom/src/facts/{github.rs,merge.rs}`;
Test `crates/loom-core/src/reconcile/tests/merge.rs`.

**Interfaces:** `Facts` gains `repos: Vec<RepoFacts { repo, component, prs_without_story, service_prs,
new_commits, paused_red_main: Option<String> }>`; `PrFact` gains `head`, `ci: CiVerdict`,
`classified: Vec<(String, Shared)>` (`Shared::{Own, Shared, Unknown}` from spec R-x), `labels`,
`auto_merge`, `mergeable`, `protected`, `approved_head`, `review: ReviewFacts { rounds, last_outcome,
pending_round }`, `held`, `ci_fix_runs`, `conflict_fix_runs`, `behind`, `patch_unchanged`. New
`Step` variants, one per row of spec §5.3: `PostChecks`, `AutoMerge`, `CiFix`, `Hold`,
`ReleaseHeld`, `ReviewRound { kind }`, `Judge`, `ReviewFix`, `ConflictFix`, `UpdateBranch`,
`EndReview { best_effort }`, `QueueMerge`, `RedMain`, `ClearRedMain`. `in_review` keeps one step per
story per pass, in the order of §5.3's table (first matching row wins); repo-level rules add their
own steps.

- [ ] **Step 1: Write the failing tests:** one `next_steps` test per row of spec §5.3, named after
  the row (e.g. `new_head_posts_checks`, `own_red_check_starts_ci_fix`, `shared_red_check_holds`,
  `third_ci_fix_blocks`, `held_released_when_default_branch_green`, `green_starts_round_one`,
  `round_five_fixed_starts_targeted_review`, `behind_and_approved_first_in_order_updates`,
  `dirty_starts_conflict_fix`, `second_conflict_fix_blocks`, `red_commit_with_green_parent_starts_red_main`,
  `red_commit_with_red_parent_starts_nothing`, `green_head_clears_red_main`,
  `story_less_pr_green_gets_one_round`), plus `ci_pending_past_max_blocks` (Review Focus 3),
  `red_main_pause_stops_update_branch_and_auto_merge` (spec R-y), `held_under_r11_opens_no_main_fix`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement the rules and the facts' gathering. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(core): the merge pipeline's rules (P07)` (`Phase: P07`).

### Task 15: Posting Loom's checks, `needs-jann`, auto-merge and `loom approve`

**Files:** Create `crates/loom/src/step/{post_checks.rs,auto_merge.rs}`, `crates/loom/src/approve_cmd.rs`;
Modify `crates/loom/src/{cli.rs,main.rs}`, the step dispatch; Test `crates/loom/tests/{merge_checks.rs,approve_cli.rs}`.

**Interfaces:** `post_checks` posts, per new head (spec R-i): `loom-contract` (P06's `evaluate` and
`post`, with `ApprovalLookup` from `approvals`), `loom-approval` (`Success` "no protected paths",
or `Failure` "waits for Jann" until an approval for this head), and adds `needs-jann` when protected.
`auto_merge` enables auto-merge (spec R-p). `loom approve <repo> <pr>` reads the head SHA, inserts
the approval, appends `ApprovalRecorded` and `NOTIFY`s (Task 7).

- [ ] **Step 1: Write the failing tests** (`// AC: TU-07.3`):
  `unprotected_pr_gets_approval_success_and_auto_merge_then_merges_on_green` (fake GitHub merges when
  all required checks pass), `protected_pr_gets_needs_jann_and_approval_failure_and_no_auto_merge`,
  `loom_approve_posts_approval_for_head_and_enables_auto_merge`, `new_push_drops_the_approval`,
  `loom_contract_posted_on_every_new_head` (`// AC: TU-07.2`), `approve_cli_names_a_missing_pr`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(cli): Loom's checks, needs-jann, auto-merge and loom approve (P07)` (`Phase: P07`).

### Task 16: CI fix runs, shared failures and held PRs

**Files:** Create `crates/loom/src/step/{ci_fix.rs,hold.rs,release_held.rs}`,
`crates/loom/src/state_sync/main_fix.rs`, `crates/loom-gate/src/main_fix.rs` (story text, as
`compliance.rs`); Modify the state sync's staged-paths check (P06 §5.11) to allow recorded main-fix
story paths; Test `crates/loom/tests/ci_fix.rs`.

**Interfaces:** `ci_fix` starts a fixer with `FixBrief::Checks` (log tail of `log_excerpt_lines`,
Task 5). `hold` classifies by spec R-x (rerun on the default branch when its result is missing or
older than `main_result_max_age`), records `held_prs`, and records one main-fix story per component
and check while none is open (spec R-l: path `components/<c>/backlog/bug-main-fix-<n>.md`, `type:
bug`, key by P06 R-n, `origin: main-fix`, `loom: ready`, one criterion "`<check>` passes on the
default branch"), unless an open R11 action covers the red commit (spec R-y). `release_held`
updates each held PR's branch when its check is green on the default branch.

- [ ] **Step 1: Write the failing tests** (`// AC: TU-07.6`):
  `own_red_check_gets_fixer_with_log_excerpt`, `review_starts_only_once_green`,
  `shared_check_holds_pr_without_counting_a_fix_run`, `two_prs_share_one_main_fix_story`,
  `main_fix_story_passes_plan_check_and_is_pushed_as_new_file`,
  `held_prs_updated_when_default_branch_green_then_reviewed`,
  `stale_default_branch_result_reruns_it_first`, `third_own_fix_run_blocks_with_checks_named`,
  `ci_pending_past_max_blocks` (Review Focus 3, scenario level).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(cli): CI fix runs and shared failures (P07)` (`Phase: P07`).

### Task 17: The review loop

**Files:** Create `crates/loom/src/step/{review_round.rs,judge.rs,review_fix.rs,end_review.rs}`;
Modify `crates/loom/src/step/loom_section.rs` (rounds and open findings); Test
`crates/loom/tests/review_loop.rs`.

**Interfaces:** `review_round` posts `loom-review` `InProgress` (round 1) and starts a reviewer
(`ReviewBrief` with earlier rulings; targeted scope after round 5's fix). `judge` calls
`Decider::judge_findings` on the round's findings and stores judgements. `review_fix` starts a
fixer with `FixBrief::Findings`. `end_review` posts `loom-review` `Success` (summary: rounds,
judgements, open findings; "best effort" when so) and updates the PR body's "## Loom" section. A
story-less PR (spec R-t): one round, findings as the check's summary and a PR comment, no judge.
A round whose head is no longer the PR's head stores its findings and starts nothing (Review
Focus 1).

- [ ] **Step 1: Write the failing tests** (`// AC: TU-07.1`):
  `two_findings_one_fixed_one_ruled_then_clean_round_posts_success`,
  `ruling_reason_is_stored_and_listed_in_pr_body`,
  `always_finding_reviewer_runs_five_rounds_then_targeted_then_best_effort`,
  `targeted_review_brief_holds_only_last_fix_scope`, `each_reviewer_is_a_fresh_run_with_no_earlier_messages`
  (run records: prompts and session ids differ, no earlier assistant message in the brief),
  `failed_reviewer_retries_once_then_blocks`, `story_less_pr_gets_findings_listed_and_no_fixer`
  (spec R-t), `stale_round_starts_no_fixer` (Review Focus 1).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(cli): the review loop (P07)` (`Phase: P07`).

### Task 18: Up-to-date branches, carry-over, conflicts

**Files:** Create `crates/loom/src/step/{update_branch.rs,conflict_fix.rs}`, `crates/loom/src/patch_id.rs`;
Test `crates/loom/tests/update_branch.rs`.

**Interfaces:** `patch_id(clone, base, head) -> String` (`git patch-id --stable` over
`git diff merge-base..head`, through `loom_run::git`). `update_branch` (one PR per repo, first in
build order, spec R-j): `PrWriter::update_branch`; on `Updated`, compare patch ids; unchanged →
copy the approval (`carried_from`) and re-post `loom-approval` and `loom-review` "carried over from
<sha>" (spec R-w); changed → a new round. `Conflict` → `conflict_fix` (spec R-z, `FixBrief::Conflict`).

- [ ] **Step 1: Write the failing tests:** `only_first_ready_pr_in_build_order_is_updated`,
  `unchanged_patch_carries_review_and_approval`, `changed_patch_starts_new_round_and_drops_approval`,
  `conflict_starts_conflict_fix_then_new_round`, `two_conflict_fixes_then_blocked_with_files`,
  `round_cap_counts_across_updates` (spec R-aa).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(cli): up-to-date branches and conflict fixes (P07)` (`Phase: P07`).

### Task 19: R11 and the notifier

**Files:** Create `crates/loom-notify/{Cargo.toml,README.md,src/lib.rs,src/ntfy.rs}`,
`crates/loom/src/step/{red_main.rs,revert.rs,clear_red_main.rs}`, `crates/loom/src/notify_reader.rs`;
Test `crates/loom-notify/tests/ntfy.rs`, `crates/loom/tests/r11.rs`.

**Interfaces:** `pub trait Notifier { fn send(&self, n: &Notification) -> BoxFuture<'_, Result<(),
NotifyError>>; }`, `Notification { title, body, priority, tags }`; `Ntfy::new(url, topic,
token_var)` (`POST {url}/{topic}`, `Authorization: Bearer` when the token variable is set).
`red_main`: `ComponentStore::pause(RedMain { sha })`, `Decider::red_main`, then `revert` or a
main-fix story, an `r11_actions` row, and a notification intent (spec R-b: intent row, send, mark
sent; `notify_reader` sends). `revert`: clone, `git revert --no-edit <sha>` on
`loom/revert-<short>`, push with the service token (`Remote`), `gh pr create` titled
`revert: <merged PR title>`, `service_prs` row, `loom-review` `Success` "revert of a reviewed
change", auto-merge. `clear_red_main` clears the cause when the head is green.

- [ ] **Step 1: Write the failing tests** (`// AC: TU-07.4`, paused clock):
  `red_merge_pauses_reverts_and_notifies_within_one_poll`, `stand_in_fix_pushes_main_fix_story_instead`,
  `red_then_green_inside_one_poll_still_triggers`, `two_merges_in_one_poll_targets_green_parent`
  (Review Focus 4), `one_action_per_red_sha_after_restart`, `pause_clears_when_head_green`,
  `revert_pr_skips_review_and_auto_merges`, `ntfy_sends_title_body_and_token` (`wiremock`),
  `notification_resent_at_most_once_after_crash_between_send_and_mark`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(cli): R11 on a red default branch, and ntfy (P07)` (`Phase: P07`).

### Task 20: The review queue

**Files:** Create `crates/loom/src/step/queue_merge.rs`; Test `crates/loom/tests/review_queue.rs`.

**Interfaces:** `queue_merge` for each new default-branch commit with a PR: `AppClient::pr_files`,
`sensitive_paths` from `component.toml`, protected paths from `.loom/protected.toml` at the merge's
parent, review facts from `MergeStore`, `risk::score`, insert keyed by merge SHA; by Jann when the
PR has no story and isn't a service PR; "Loom revert" for service PRs.

- [ ] **Step 1: Write the failing tests** (`// AC: TU-07.5`): `every_merge_gets_one_row_with_score_and_reasons`
  (a scripted history: a Loom story merge, one that left the open list between polls, one of Jann's,
  a revert), `second_pass_adds_none`, `best_effort_review_ranks_above_clean_small_change`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(cli): every merge in the review queue (P07)` (`Phase: P07`).

### Task 21: R6's exact-revert exception

**Files:** Modify `crates/loom-gate/src/contract/input.rs` (`exact_revert_of: Option<String>`),
`crates/loom-gate/src/rules/contract/r06_weakening.rs`; Test `crates/loom-gate/tests/contract_rules.rs`.

**Interfaces:** `build_input` sets `exact_revert_of` when `git diff merge-base..head` is byte-equal to
`git diff C..C^` for a commit `C` named by the PR's `This reverts commit <C>` line and reachable from
the base (spec R-u). R6 then lets `no-fewer` ratchets fall; everything else unchanged.

- [ ] **Step 1: Write the failing tests:** `exact_revert_removing_tests_passes_r6`,
  `revert_plus_one_more_deleted_test_fails_r6`, `revert_does_not_excuse_added_ignore`,
  `revert_of_commit_not_on_base_fails_r6`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(gate): an exact revert may take back its tests (P07)` (`Phase: P07`).

### Task 22: Configuration and the server's wiring

**Files:** Modify `crates/loom/src/{config.rs,serve.rs}`; Test `crates/loom/tests/{config.rs,serve.rs}`.

**Interfaces:** `[merge]` (`ci_fix_runs` 3, `review_rounds` 5, `log_excerpt_lines` 400,
`main_result_max_age` "24h", `conflict_fix_runs` 2, `ci_pending_max` "2h"), `[notify]` (`ntfy_url`,
`topic`, `token_env`), `RoleCaps.reviewer`/`fixer`; all `#[serde(default)]`, unknown keys errors.
`Server::run` joins `watch_task`, the bus bridge, `notify_reader` and the pruning job.

- [ ] **Step 1: Write the failing tests:** `merge_and_notify_defaults`, `unknown_merge_key_is_an_error`,
  `serve_starts_watch_and_bus_tasks` (assemble with the test stand-in; every task registered).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(cli): the merge pipeline in loom serve (P07)` (`Phase: P07`).

### Task 23: One end-to-end scenario per AC

**Files:** Create `crates/loom/tests/pipeline.rs`; extend `crates/loom/tests/support/` (a fake
GitHub script runner over `loom-github`'s fakes, spec R-r).

**Interfaces:** Consumes everything above. P05's harness plus the fake GitHub; Linux, CI.

- [ ] **Step 1:** Write one scenario per AC, each from a `ready` story to its end state, with the
  test stand-in: `story_pr_reviewed_and_merged_end_to_end` (`// AC: TU-07.1`, `// AC: TU-07.3`),
  `red_ci_fixed_then_reviewed_then_merged` (`// AC: TU-07.6`), `protected_pr_waits_for_loom_approve`
  (`// AC: TU-07.3`), `red_main_reverted` (`// AC: TU-07.4`), `merges_land_in_queue`
  (`// AC: TU-07.5`).
- [ ] **Step 2:** Run → PASS (the parts exist; a failure here is a bug in a part, fixed in its task's
  code with a test there first).
- [ ] **Step 3:** Commit `test(cli): the merge pipeline end to end (P07)` (`Phase: P07`).

### Task 24: The protection live test and the setup guide

**Files:** Create `crates/loom-github/tests/protection_live.rs`; Modify `crates/loom-github/README.md`
(the App's permissions now include **Actions: read**; how to set the sandbox repo's branch
protection: required checks `loom-review`, `loom-contract`, `loom-approval`, each with source
"GitHub App: Loom", plus the repo's own checks; how to make the worker test token: fine-grained,
the sandbox repo, Contents and Pull requests write, Commit statuses write).

**Interfaces:** Env: `LOOM_GITHUB_APP_ID`, `LOOM_GITHUB_APP_KEY_FILE`, `LOOM_LIVE_SANDBOX_COMPONENT`
(`owner/name`), `LOOM_LIVE_WORKER_TOKEN`.

- [ ] **Step 1:** Write `worker_token_cannot_satisfy_loom_checks` (`// AC: TU-07.2`), ignored with
  `#[ignore = "needs the Loom GitHub App, its key, a worker token and the sandbox component repo with branch protection set; run by hand (decision 0044)"]`,
  steps of spec R-q: branch and PR with the worker token; status `loom-review` success with it; a
  check run with it → 403; PR `mergeable_state` `blocked`; the rules pin all three checks to the
  App's id; App posts all three → mergeable; close the PR, delete the branch (also on failure, in a
  guard).
- [ ] **Step 2:** Ask Jann to run it: `cargo nextest run -p loom-github --run-ignored only protection_live`.
  Record his result in the trial record and the PR.
- [ ] **Step 3:** Commit `test(github): a worker token can't satisfy Loom's checks (P07)` (`Phase: P07`).

### Task 25: READMEs, the full gate, the trial record, the PR

- [ ] **Step 1:** READMEs: `loom-github` (what it owns, the App setup guide), `loom-notify`,
  `loom-store` (events, snapshots, merge records), `loom` (`loom approve`, `[merge]`, `[notify]`).
- [ ] **Step 2:** Run `cargo xtask gate` and read its output; every check passes, coverage over the
  80 % floor. Run `cargo xtask pr` for the title and body.
- [ ] **Step 3:** Fill in Step 2 of `docs/trial/P07-merge-pipeline.md` (tokens, cost, wall time,
  plan gaps, plan changes).
- [ ] **Step 4:** Push; open the PR `feat: the merge pipeline and review check (P07)` with the
  filled template, every ruling of this plan listed, the kit pin named; watch it with
  `cargo xtask pr-watch` until green (decision 0049). Don't enable auto-merge.

---

## Rulings made while planning

- **Ruling: one PR for the whole phase, plus the kit fork PR** — P06 and P05 split protected work
  out; P07's protected parts (decisions, umbrella, contract R6, gate.md, `CLAUDE.md`) go in the
  refinement's own PR, so the implementation PR touches no protected path. — Cost if wrong: a
  second implementation PR.
- **Ruling: `CheckRunPost` gets `state: CheckState` instead of `success: bool`** (Task 3) —
  `loom-review` needs `in_progress`; one type for every post. — Cost: P06's call sites change once.
- **Ruling: `ci_pending_max` (2 h)** (Review Focus 3) — a check that never concludes must not hold
  a story forever, and must never count as green. — Cost if wrong: a number in the config.
- **Ruling: the exact revert is found through git's own `This reverts commit <sha>` line** (Task 21)
  — `git revert` writes it; the byte-equal diff is the proof, the line only names the candidate. —
  Cost: a hand-made revert without the line is judged like any PR.
- **Ruling: `reqwest` for GitHub only in `loom-github`, checked by a test** (Task 3) — TU-07.2's
  "only the App posts" in code, not just in review (directive 6). — Cost: none.

## Rulings made while implementing

(Filled in by the implementation session.)
