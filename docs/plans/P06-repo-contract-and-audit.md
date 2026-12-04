# P06 · Repo contract and audit — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to
> implement this plan task-by-task, in a fresh session (`CLAUDE.md`). Steps use checkbox
> (`- [ ]`) syntax for tracking.

**Goal:** `loom audit` checks a component repo against R1–R12, `loom contract` computes and posts
the `loom-contract` check of a PR (R4–R8) through the Loom GitHub App, and a nightly audit pauses a
drifted component and pushes a compliance story, clearing the pause when an audit passes again.

**Architecture:** `loom-gate` reads a repo through a Loom-owned git clone (`loom_run::git`, T5) and
GitHub facts through ports; every rule is one module registered by one line in an audit or a
contract registry; R6's weakening rules are ast-grep rules counted as ratchets at the merge base
and the head. The GitHub App client (`octocrab`) implements the GitHub ports. The component pause
lives in `loom-core` (status, `may_start`) and `loom-store` (events, current state, compliance
story records); `loom`'s state sync mirrors it and pushes compliance stories; `loom::audit_task`
runs the nightly and after-merge audits.

**Tech Stack:** Rust 1.99.1 (edition 2024); `ast-grep-core`, `ast-grep-config`,
`ast-grep-language` 0.51 (`default-features = false`, features `tree-sitter-rust`,
`tree-sitter-typescript`); `octocrab` (`default-features = false`, features `rustls`,
`rustls-ring`, `jwt-rust-crypto`, `default-client`, `retry`, `timeout`, `tracing`);
`git-conventional`, `globset`, `toml`, `serde_json`, `serde-saphyr`, `regex`, `sqlx`, `time`,
`tokio`, `thiserror`, `tracing`, `clap`; the `git` CLI through `loom_run::git`; gitleaks 8.30.1
(pinned in `gate/tools.toml`); dev: `tempfile`, `wiremock`.

**Spec:** `docs/specs/phases/P06-repo-contract-and-audit.md` (approved by Jann, 1 Dec 2026) and
`docs/repo-contract.md` (approved with it). Read both whole before Task 1: the spec's rulings R-a
to R-w bind every task, and **the contract document is the rule text**: each rule's **Check** part
is what the code does and its **Fails when** list is the set of failing fixtures. Decisions
0033–0037.

**Before Task 1:**
1. The spec PR (this phase's spec, `docs/repo-contract.md`, decisions 0033–0037, the umbrella's
   version 10) has merged to `main`. Merge `origin/main` into this branch so `ac-trace` finds the
   phase's ACs. If it hasn't merged, stop and ask Jann.
2. A throwaway PostgreSQL for the store tests: `LOOM_TEST_DATABASE_URL` set, or let
   `cargo xtask gate --only test` start one (`cargo xtask db`).
3. gitleaks 8.30.1 on `PATH` (R10's tests run it; `cargo xtask tools` names the download).

---

## Files and areas P06 touches

Task 1 is a separate gate PR (protected paths only). Everything else is the phase PR and touches
no protected path; the root `Cargo.toml` is protected only in `[workspace.lints]`, which P06
doesn't touch. **If `cargo deny` refuses a new dependency (a grammar's licence, a second TLS
stack), stop and ask Jann** (`deny.toml` is protected).

| Area | Paths | Tasks | PR |
|---|---|---|---|
| Gate: theos-loom's `.loom/` files, gitleaks for the test jobs | `.loom/checks.toml`, `.loom/weakening/loom.toml`, `xtask/src/tools.rs`, `.github/actions/setup/action.yml`, `xtask/tests/workflows.rs` | 1 | gate PR, waits for Jann |
| Workspace | `Cargo.toml` (`[workspace.dependencies]` only), `Cargo.lock` | 2, 5, 6, 10 | phase |
| Component state | `crates/loom-core/src/{lib.rs,component.rs}`, `crates/loom-core/README.md` | 2 | phase |
| Planning model | `crates/loom-plan/src/model/{ticket_common.rs,component_mirror.rs,mod.rs}`, `crates/loom-plan/src/{read/classify.rs,repo.rs,mirror.rs,schema.rs}`, `crates/loom-plan/tests/**`, `crates/loom-plan/schemas/**` | 3 | phase |
| Store | `crates/loom-store/migrations/0003_component.sql`, `crates/loom-store/src/{lib.rs,error.rs}`, `crates/loom-store/src/component/**`, `crates/loom-store/tests/component.rs`, `crates/loom-store/README.md` | 4 | phase |
| Gate library | `crates/loom-gate/**` | 5–10, 12 | phase |
| CLI, sync, audit task | `crates/loom/{Cargo.toml,README.md}`, `crates/loom/src/{cli.rs,main.rs,lib.rs}`, `crates/loom/src/{audit_cmd.rs,contract_cmd.rs}`, `crates/loom/src/state_sync/**`, `crates/loom/src/audit_task/**`, `crates/loom/tests/{audit_cli.rs,contract_cli.rs,state_sync_compliance.rs,audit_task.rs}` | 11, 12, 13 | phase |
| Trial | `docs/trial/P06-repo-contract-and-audit.md` | 14 | phase |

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

## Acceptance criteria (umbrella §9 P06, verbatim)

**TU-06 Contract**
- TU-06.1 `docs/repo-contract.md` defines R1–R12 in testable detail.
- TU-06.2 `loom audit <repo>` checks each rule and reports pass or fail with the reason. Each
  rule has a test with a passing and a failing fixture repo.
- TU-06.3 The `loom-contract` check, computed by Loom's service and posted by the App, fails a PR for each violation of R4, R5, R6,
  R7 and R8. Each case is tested.
- TU-06.4 The nightly audit detects drift in branch protection and checks, pauses the component,
  and creates a compliance story.

## Review Focus

Inputs the spec implies but no AC names; each has its test in the owning task.

1. **CRLF and non-UTF-8 files.** A test file checked in with CRLF line ends still yields its
   `AC:` tags and its ast-grep matches; a binary or non-UTF-8 file is skipped by the tag scan and
   the ratchet, never a crash. Content is always read from git objects (`git show`), never the
   working tree, so `core.autocrlf` can't change a count. Tests in Task 6.
2. **A broken weakening rule at the PR's base** (YAML that doesn't parse, an unknown language):
   R6 fails with the parse reason, and R4, R5, R7 and R8 are still evaluated and reported; the
   check never errors out as a whole. Test in Task 9.
3. **A moved test file** (renamed, content unchanged): R6 passes (totals over changed files,
   R-j), and R4 still finds the moved file's tags. Test in Task 9.
4. **The App isn't installed on the repo** (installation lookup 404) or its key file is missing:
   `loom audit` and `loom contract` exit 2 with a message naming the repo and the missing piece,
   never a panic and never the key's content. Tests in Tasks 10 and 11.
5. **A protected path changed with another case** (`.GITHUB/workflows/ci.yml`, `claude.md`):
   still protected in the contract (R5 and R6 fail without approval), as protected globs ignore
   case. Test in Task 9.

---

## Shared vocabulary (the types tasks hand to each other)

`loom-core::component` (Task 2):

```rust
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PauseCause { Drift { rules: BTreeSet<String> }, Jann, RedMain }   // rules: "R3", …
pub enum ComponentStatus { Active, Paused { causes: Vec<PauseCause> } }      // causes: no duplicates by kind, sorted by kind
pub enum RunPurpose { Compliance, Other }
pub enum StoryKind { Files, Settings }                                       // a compliance story's kind (R-m)
pub fn may_start(status: &ComponentStatus, purpose: RunPurpose) -> bool;
pub struct ComponentRef { pub project: String, pub component: String }
pub struct ComponentSnapshot { pub component: ComponentRef, pub status: ComponentStatus }
```

`PauseCause` equality for "already there" is by kind (`Drift` with other rules replaces the old
`Drift`, R-l).

`loom-gate` (Tasks 5–10):

```rust
pub struct RepoId { pub owner: String, pub name: String }        // FromStr "owner/name"; from a git URL too
pub enum Verdict { Pass, Fail, NotApplicable }
pub struct RuleResult { pub rule: RuleId, pub verdict: Verdict, pub reasons: Vec<String> }
pub enum RuleId { R1, R2, …, R12 }                               // Display "R1"; name() "README and agent instructions" (contract headings)
pub struct Report { pub results: Vec<RuleResult> }               // fn passed(&self) -> bool; fn table(&self) -> String; JSON via serde
pub struct Checkout { /* clone path */ }                          // Task 5
pub struct Change { pub path: String, pub kind: ChangeKind }     // ChangeKind { Added, Modified, Deleted }; renames: Deleted + Added
pub struct CommitInfo { pub sha: String, pub message: String }
pub struct GithubFacts { pub settings: RepoSettings, pub protection: Protection, pub check_runs: Vec<CheckRunFact> }
pub struct RepoSettings { pub allow_squash_merge: bool, pub allow_merge_commit: bool, pub allow_rebase_merge: bool }
pub struct Protection { pub exists: bool, pub required_checks: Vec<RequiredCheck>, pub strict: bool,
                        pub pull_request_required: bool, pub force_push_blocked: bool, pub deletion_blocked: bool,
                        pub linear_history: bool, pub allowed_merge_methods: Option<Vec<String>>, pub bypass_possible: bool }
pub struct RequiredCheck { pub context: String, pub app_id: Option<u64> }
pub struct CheckRunFact { pub name: String, pub status: String, pub conclusion: Option<String>, pub app_id: Option<u64>, pub url: String }
pub struct PullRequestFacts { pub number: u64, pub title: String, pub body: String, pub base_ref: String, pub base_sha: String, pub head_sha: String }
pub struct RunRecord { pub run_id: String, pub story: String }  // story: a key, "ED-12"
pub struct CheckRunPost { pub name: String, pub head_sha: String, pub success: bool, pub title: String, pub summary: String }
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;   // as loom::state_sync's
pub trait GithubReader: Send + Sync {
    fn repo_facts<'a>(&'a self, repo: &'a RepoId, branch: &'a str, head_sha: &'a str) -> BoxFuture<'a, Result<GithubFacts, GithubError>>;
    fn pull_request<'a>(&'a self, repo: &'a RepoId, number: u64) -> BoxFuture<'a, Result<PullRequestFacts, GithubError>>;
}
pub trait CheckPoster: Send + Sync { fn post<'a>(&'a self, repo: &'a RepoId, check: &'a CheckRunPost) -> BoxFuture<'a, Result<(), GithubError>>; }
pub trait RunLookup: Send + Sync { fn run_for_pr<'a>(&'a self, repo: &'a RepoId, pr: u64) -> BoxFuture<'a, Result<Option<RunRecord>, PortError>>; }
pub trait ApprovalLookup: Send + Sync { fn approved<'a>(&'a self, repo: &'a RepoId, pr: u64, head_sha: &'a str) -> BoxFuture<'a, Result<bool, PortError>>; }
```

Fakes (`loom_gate::testing`, behind a `testing` feature that only dev-dependencies enable):
`FakeGithub` (facts and PRs from `github.toml`/`pr.toml` fixtures, records posted checks),
`FakeRuns`, `FakeApprovals`.

---

### Task 1: The gate PR for theos-loom's `.loom/` files and gitleaks in the test jobs (spec §5.12)

Its own worktree and branch: `git worktree add .worktrees/gate-p06-loom-files -b
gate/p06-loom-files origin/main`. Every path here is protected, so this PR waits for Jann (hard
rule 2). Open it, then go on with Task 2 in the phase worktree without waiting.

**Files:**
- Modify: `.loom/checks.toml` (`roles = ["secrets"]` on the `gate` check; nothing else),
  `xtask/src/tools.rs` (`needed_by`: `Test` and `Coverage` also need `Tool::Gitleaks`; doc
  comment says why: R10's tests in `loom-gate`), `.github/actions/setup/action.yml` (the gitleaks
  step runs when the parts contain `secrets`, `test` or `coverage`), `xtask/tests/workflows.rs`
  (the asserted `if:` condition), any `xtask` unit test of `needed_by`
- Create: `.loom/weakening/loom.toml`:

```toml
# R6 thresholds of this repository (docs/repo-contract.md §1.3): a floor may not go down, the
# allowed drop may not go up.
format = 1

[[threshold]]
file = "gate/thresholds.toml"
pointer = "/floors/library"
weaker = "lower"

[[threshold]]
file = "gate/thresholds.toml"
pointer = "/floors/binary"
weaker = "lower"

[[threshold]]
file = "gate/thresholds.toml"
pointer = "/max_drop"
weaker = "higher"
```

- [ ] **Step 1: Update the failing tests.** `needed_by` tests: `Check::Test` →
  `[CargoNextest, Uv, Gitleaks]`, `Check::Coverage` → `[CargoLlvmCov, CargoNextest, Uv, Gitleaks]`;
  `gitleaks_is_downloaded_and_verified_against_the_release_checksums` asserts the new `if:`.
- [ ] **Step 2:** `cargo test -p xtask tools workflows` → FAIL.
- [ ] **Step 3:** Make the changes above.
- [ ] **Step 4:** `cargo test -p xtask` → PASS; `cargo xtask gate` → every part passes.
- [ ] **Step 5:** Commit `ci(gate): run gitleaks in the test jobs and declare R10 and R6 data`,
  push, open the PR `ci(gate): run gitleaks in the test jobs and declare R10 and R6 data (gate)`
  with the template filled and the protected paths listed. Never enable auto-merge, never ask for
  a merge (hard rule 2); tell Jann it waits for him and that the phase PR's CI needs it merged.

### Task 2: The component status

**Files:**
- Create: `crates/loom-core/src/component.rs`
- Modify: `crates/loom-core/src/lib.rs` (`pub mod component;`), `crates/loom-core/README.md`

**Interfaces:**
- Produces: the `loom-core::component` types of the shared vocabulary, plus
  `ComponentStatus::with(self, cause: PauseCause) -> ComponentStatus` (adds or replaces by kind)
  and `ComponentStatus::without(self, kind: PauseKind) -> ComponentStatus` (removes; the last one
  removed gives `Active`), `pub enum PauseKind { Drift, Jann, RedMain }`,
  `PauseCause::kind(&self) -> PauseKind`. All derive `Debug, Clone, PartialEq, Eq, Serialize,
  Deserialize`.

- [ ] **Step 1: Write the failing tests** (unit, `// AC: TU-06.4`):
  `active_may_start_everything` (`Active` → true for both purposes);
  `drift_only_lets_compliance_start` (`Paused{[Drift]}` → `Compliance` true, `Other` false);
  `any_other_cause_stops_everything` (`[Drift, Jann]`, `[RedMain]`, `[Jann]` → false for both);
  `with_replaces_drift_rules` (`Drift{R3}` then `with(Drift{R2})` → one `Drift{R2}`);
  `without_last_cause_is_active`; `serde_round_trip` (JSON of `Paused{[Drift{R2,R3}]}` is
  `{"paused":{"causes":[{"kind":"drift","rules":["R2","R3"]}]}}`-shaped and parses back; the
  builder picks the exact shape and asserts it).
- [ ] **Step 2:** `cargo test -p loom-core component` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo test -p loom-core` → PASS.
- [ ] **Step 5:** Commit `feat(core): a component's pause with its causes` (footer `Phase: P06`).

### Task 3: `origin: compliance` and the component mirror in `loom-plan`

**Files:**
- Create: `crates/loom-plan/src/model/component_mirror.rs`
- Modify: `crates/loom-plan/src/model/{ticket_common.rs,mod.rs}`, `crates/loom-plan/src/read/classify.rs`
  (`_state/<component>/component.toml` is a component mirror, every other `_state/` file stays a
  `StateMirror`), `crates/loom-plan/src/repo.rs` (`PlanningRepo.component_mirrors:
  Vec<ComponentMirrorFile>`), `crates/loom-plan/src/mirror.rs`, `crates/loom-plan/src/schema.rs`
  (the new type's schema), `crates/loom-plan/schemas/` (regenerated), `crates/loom-plan/README.md`

**Interfaces:**
- Consumes: `loom_core::component::{ComponentSnapshot, ComponentStatus, PauseCause}`.
- Produces: `Origin::Compliance` (serde `compliance`); `pub struct ComponentMirror { pub format:
  Format, pub status: ComponentStatus }` (TOML: `format = 1`, `status = "active"` or a table with
  `paused` and `causes`; `deny_unknown_fields`) with `ComponentMirror::parse(path, text) ->
  Result<ComponentMirror, Finding>`; `pub struct ComponentMirrorFile { pub path: String, pub
  component: String, pub mirror: ComponentMirror }`; `mirror::render_components(components:
  &[ComponentSnapshot], repo: &PlanningRepo) -> BTreeMap<String, String>` (one
  `_state/<component>/component.toml` per snapshot whose component folder exists in `repo`;
  deterministic text).

- [ ] **Step 1: Write the failing tests** (`// AC: TU-06.4`): `origin_compliance_parses` (a
  backlog leaf with `origin: compliance` reads without findings and `loom plan check` reports
  nothing for it); `component_mirror_round_trips` (render of `Paused{[Drift{R3}]}` parses back
  equal); `component_mirror_unknown_key_is_a_finding`; `render_skips_unknown_components`;
  `component_toml_in_state_is_not_an_epic_mirror` (a fixture repo with
  `_state/editor/component.toml` and `_state/editor/ED-1.toml` reads both into the right lists and
  passes `loom plan check`); the schema test lists the new schema file.
- [ ] **Step 2:** `cargo test -p loom-plan` → FAIL.
- [ ] **Step 3:** Implement; regenerate the schemas with `cargo run -p loom -- plan schemas
  crates/loom-plan/schemas`.
- [ ] **Step 4:** `cargo test -p loom-plan` → PASS.
- [ ] **Step 5:** Commit `feat(plan): compliance stories and the component mirror` (`Phase: P06`).

### Task 4: The component store and compliance story records

**Files:**
- Create: `crates/loom-store/migrations/0003_component.sql`,
  `crates/loom-store/src/component/{mod.rs,apply.rs,read.rs,stories.rs,verify.rs}`,
  `crates/loom-store/tests/component.rs`
- Modify: `crates/loom-store/src/{lib.rs,error.rs}`, `crates/loom-store/README.md`

**Interfaces:**
- Consumes: Task 2's types (`StoryKind` included); P02's `Actor`, the `loom_state` channel and its `pg_notify` pattern.
- Produces:

```rust
pub struct ComponentStore { /* PgPool */ }                 // ComponentStore::new(pool)
pub struct PauseRequest { pub component: ComponentRef, pub change: PauseChange, pub actor: Actor, pub idempotency_key: String }
pub enum PauseChange { Pause(PauseCause), Clear(PauseKind) }
impl ComponentStore {
    pub async fn change(&self, request: &PauseRequest) -> Result<ComponentStatus, StoreError>;   // event + current state + notify, one transaction; same key and change → stored result
    pub async fn status(&self, component: &ComponentRef) -> Result<ComponentStatus, StoreError>; // Active when no events
    pub async fn snapshot(&self, project: &str) -> Result<Vec<ComponentSnapshot>, StoreError>;
    pub async fn verify(&self, project: &str) -> Result<(), StoreError>;                         // rebuild from events, compare; Diverged on difference
    pub async fn open_story(&self, story: &NewComplianceStory) -> Result<ComplianceStory, StoreError>;
    pub async fn open_stories(&self, component: &ComponentRef) -> Result<Vec<ComplianceStory>, StoreError>;
    pub async fn to_push(&self, project: &str) -> Result<Vec<ComplianceStory>, StoreError>;     // recorded, not pushed
    pub async fn mark_pushed(&self, id: i64, path: &str, blob: &str) -> Result<(), StoreError>;
    pub async fn close(&self, id: i64, how: StoryClose) -> Result<(), StoreError>;             // StoryClose { Passed, Final, Dropped }
    pub async fn to_drop(&self, project: &str) -> Result<Vec<ComplianceStory>, StoreError>;    // closed as Passed, pushed, not yet dropped in git
    pub async fn mark_dropped(&self, id: i64) -> Result<(), StoreError>;
}
pub struct NewComplianceStory { pub component: ComponentRef, pub kind: StoryKind, pub key: String, pub rules: BTreeSet<String>, pub text: String }
pub struct ComplianceStory { pub id: i64, pub component: ComponentRef, pub kind: StoryKind, pub key: String, pub rules: BTreeSet<String>,
                             pub text: String, pub path: Option<String>, pub blob: Option<String>, pub pushed_at: Option<OffsetDateTime>,
                             pub closed: Option<StoryClose>, pub dropped_in_git: bool }
```

`open_story` refuses (`StoreError::StoryOpen`) a second open story of the same component and kind
(R-o; a partial unique index). Tables as spec §5.7; every row carries the project (P02's R-c).

- [ ] **Step 1: Write the failing tests** (`crates/loom-store/tests/component.rs`, throwaway
  database, `// AC: TU-06.4`): `pause_then_clear_is_active_again`;
  `drift_with_other_rules_replaces_not_stacks`; `same_key_same_change_returns_stored`;
  `same_key_other_change_is_idempotency_mismatch`; `change_notifies_loom_state` (a
  `StateStore::listener` receives the project); `verify_reports_a_corrupted_state_row`;
  `second_open_story_of_a_kind_is_refused_but_other_kind_is_fine`;
  `closed_story_allows_a_new_one`; `to_push_and_mark_pushed`; `to_drop_lists_passed_pushed_stories_only`.
- [ ] **Step 2:** `cargo nextest run -p loom-store component` → FAIL.
- [ ] **Step 3:** Implement (migration through `sqlx migrate`, as P02's `0002_state.sql`).
- [ ] **Step 4:** `cargo nextest run -p loom-store` → PASS (P02's tests too).
- [ ] **Step 5:** Commit `feat(store): component pauses and compliance stories` (`Phase: P06`).

### Task 5: `loom-gate`'s base: report, checkout, `.loom/` formats, ports, fixtures

**Files:**
- Create: `crates/loom-gate/src/{report.rs,ports.rs,testing.rs}`, `crates/loom-gate/src/repo/{mod.rs,checkout.rs,repo_id.rs}`,
  `crates/loom-gate/src/config/{mod.rs,checks.rs,protected.rs,weakening.rs}`,
  `crates/loom-gate/tests/support/mod.rs` (the fixture builder), `crates/loom-gate/tests/config.rs`,
  `crates/loom-gate/tests/fixtures/repos/pass/**` (the passing repo, Rust and TypeScript, with its
  `github.toml`)
- Modify: `crates/loom-gate/{Cargo.toml,src/lib.rs}`, `Cargo.toml` (workspace deps), `crates/loom-run/src/lib.rs` only if a git helper it already has must become public

**Interfaces:**
- Consumes: `loom_run::git::{run, run_str, run_network}`.
- Produces: the shared vocabulary's report, port and fact types; and

```rust
impl Checkout {
    pub async fn open_or_clone(data_dir: &Path, component: &str, url: &str) -> Result<Checkout, GateError>; // <data_dir>/clones/<component>
    pub async fn fetch(&self, refspecs: &[&str]) -> Result<(), GateError>;
    pub async fn resolve(&self, rev: &str) -> Result<String, GateError>;            // full sha
    pub async fn merge_base(&self, a: &str, b: &str) -> Result<String, GateError>;
    pub async fn changes(&self, from: &str, to: &str) -> Result<Vec<Change>, GateError>;   // --no-renames
    pub async fn files(&self, commit: &str) -> Result<Vec<String>, GateError>;              // ls-tree -r
    pub async fn read(&self, commit: &str, path: &str) -> Result<Option<Vec<u8>>, GateError>; // None when absent
    pub async fn blob_id(&self, commit: &str, path: &str) -> Result<Option<String>, GateError>;
    pub async fn commits(&self, from: &str, to: &str) -> Result<Vec<CommitInfo>, GateError>; // oldest first
    pub async fn last_commits(&self, rev: &str, n: usize) -> Result<Vec<CommitInfo>, GateError>;
}
pub struct LoomFiles { pub checks: Result<ChecksToml, ConfigError>, pub protected: Result<ProtectedToml, ConfigError>, pub weakening: Result<WeakeningConfig, ConfigError> }
pub async fn read_loom_files(checkout: &Checkout, commit: &str) -> Result<LoomFiles, GateError>;
impl ProtectedToml {
    pub fn is_protected(&self, path: &str) -> bool;
    pub async fn touched_tables(&self, checkout: &Checkout, from: &str, to: &str) -> Result<Vec<String>, GateError>; // "Cargo.toml#workspace.lints" for each table that differs
}
```

`ChecksToml`, `ProtectedToml`, `WeakeningConfig` (rule YAML files as text plus `loom.toml`) are the
formats of `docs/repo-contract.md` §1, strict (`deny_unknown_fields`), `format` optional in the two
existing files. `GateError` (typed, `thiserror`) for git and I/O; `ConfigError` names file and key.

**Fixtures** (spec §5.13): `tests/support::Fixture::build(name: &str, overlays: &[&str]) ->
Result<Fixture, …>` copies `fixtures/repos/pass`, applies each overlay directory from
`fixtures/repos/overlays/<overlay>/` (files replace; a `.remove` file lists paths to delete; a
`github.toml` patches the facts as a TOML merge), and commits through `loom_run::git` into a temp
repo with a fixed author and date; returns the path, the head sha and the `GithubFacts`.
`Fixture::pr(base_overlays, head_overlays, commits: &[&str])` builds a base commit and a head
branch (the head overlays in the first commit, one `--allow-empty` commit per further message).

- [ ] **Step 1: Write the failing tests:** `checks_toml_reads_theos_loom_s_own_file` (the real
  `.loom/checks.toml` of this repo, read with `include_str!`); `checks_toml_unknown_key_names_it`;
  `protected_matches_any_case_except_exactly` (`.GITHUB/x` protected; `docs/plans/a.md` excepted,
  `DOCS/PLANS/a.md` not); `protected_reads_theos_loom_s_own_file`; `weakening_loom_toml_parses`;
  `checkout_changes_report_rename_as_delete_and_add`; `checkout_read_is_from_git_not_worktree`;
  `fixture_pass_builds` (`// AC: TU-06.2` on the last).
- [ ] **Step 2:** `cargo nextest run -p loom-gate` → FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** `cargo nextest run -p loom-gate` → PASS.
- [ ] **Step 5:** Commit `feat(gate): checkout, .loom formats, report and ports` (`Phase: P06`).

### Task 6: AC tags and the weakening engine

**Files:**
- Create: `crates/loom-gate/src/tags.rs`, `crates/loom-gate/src/weakening/{mod.rs,ratchet.rs,thresholds.rs,builtin.rs}`,
  `crates/loom-gate/src/weakening/packs/{rust.yml,typescript.yml}`, `crates/loom-gate/tests/weakening.rs`
- Modify: `crates/loom-gate/Cargo.toml` (ast-grep crates as in the tech stack, `regex`)

**Interfaces:**
- Consumes: `Checkout`, `WeakeningConfig`, `Change`.
- Produces:

```rust
pub struct Tag { pub path: String, pub line: u32, pub ids: Vec<String> }
pub fn scan_tags(path: &str, content: &[u8]) -> Vec<Tag>;            // R-i; skips non-UTF-8; CRLF-safe
pub struct Ratchet { pub rule_id: String, pub direction: RatchetDirection, pub message: String, /* compiled ast-grep rule */ }
pub enum RatchetDirection { NoMore, NoFewer }
pub fn load_rules(config: &WeakeningConfig) -> Result<Vec<Ratchet>, Vec<String>>;   // built-ins minus disable, plus the repo's; errors as reasons
pub struct RatchetOutcome { pub rule_id: String, pub direction: RatchetDirection, pub base: usize, pub head: usize, pub lines: Vec<(String, u32)> }
pub async fn count(checkout: &Checkout, rules: &[Ratchet], changes: &[Change], merge_base: &str, head: &str) -> Result<Vec<RatchetOutcome>, GateError>; // R-j, R-w
pub fn threshold_moved(base: Option<&[u8]>, head: Option<&[u8]>, t: &Threshold) -> Result<Option<String>, String>; // Some(reason) when weaker
pub const BUILTIN_IDS: &[&str] = &["rust-ignore-without-reason", "rust-allow", "rust-expect-without-reason", "rust-test",
                                   "ts-eslint-disable", "ts-skip", "ts-only", "ts-test"];
```

- [ ] **Step 1: Write the failing tests** (`// AC: TU-06.3`): for every built-in id a positive
  and a negative snippet (`rust_ignore_with_reason_does_not_match`, `rust_ignore_bare_matches`, …,
  `ts_test_counts_it_and_test_calls`); `tags_one_and_several_ids`, `tags_after_hash_comment`,
  `tags_in_crlf_file`, `tags_skip_non_utf8` (Review Focus 1); `ratchet_no_more_fails_on_more`,
  `ratchet_no_fewer_fails_on_fewer`, `ratchet_moved_test_nets_zero` (Review Focus 3),
  `ratchet_counts_crlf_file_like_lf`; `repo_rule_yml_adds_a_rule`, `disable_removes_builtin`,
  `unknown_language_is_a_reason`, `bad_yaml_is_a_reason` (Review Focus 2);
  `threshold_lower_floor_is_weaker`, `threshold_higher_max_drop_is_weaker`,
  `threshold_pointer_gone_is_weaker`, `threshold_reads_toml_json_yaml`.
- [ ] **Step 2:** `cargo nextest run -p loom-gate weakening tags` → FAIL.
- [ ] **Step 3:** Implement. Rules are parsed with `ast-grep-config` (its `SerializableRuleConfig`
  deserialised from YAML, then compiled against the languages of `ast-grep-language`); matches
  are counted with `ast-grep-core` on the file text read from git. `metadata.loom-ratchet` is
  read from the rule's `metadata`. The packs are `include_str!`.
- [ ] **Step 4:** `cargo nextest run -p loom-gate` → PASS; `cargo deny --locked check` → PASS (if
  not: stop and ask Jann, risk 1).
- [ ] **Step 5:** Commit `feat(gate): AC tags and weakening rules as ratchets` (`Phase: P06`).

### Task 7: Audit rules R1, R2, R9, R10, R11, R12

**Files:**
- Create: `crates/loom-gate/src/rules/{mod.rs,audit/mod.rs}`,
  `crates/loom-gate/src/rules/audit/{r01_readme.rs,r02_declared_checks.rs,r09_reproducible.rs,r10_secrets.rs,r11_main_green.rs,r12_hardware.rs}`,
  `crates/loom-gate/src/audit.rs`, `crates/loom-gate/tests/audit_rules.rs`,
  `crates/loom-gate/tests/fixtures/repos/overlays/<rule>-<case>/**`

**Interfaces:**
- Consumes: Task 5 and 6.
- Produces:

```rust
pub struct AuditInput<'a> { pub checkout: &'a Checkout, pub commit: String, pub files: Vec<String>, pub loom: LoomFiles,
                            pub github: GithubFacts, pub app_id: u64, pub plan: Option<PlanContext<'a>> }
pub struct PlanContext<'a> { pub repo: &'a loom_plan::PlanningRepo, pub component: String, pub merged_stories: BTreeSet<String> }
pub trait AuditRule: Send + Sync { fn id(&self) -> RuleId; fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult>; }
pub static AUDIT_RULES: &[&dyn AuditRule];        // one line per rule, R1..R12 in order
pub async fn run_audit(input: &AuditInput<'_>) -> Report;
pub struct SecretScan { pub gitleaks: PathBuf }   // R10: `gitleaks dir` over a `git archive` of the commit into a temp dir, JSON report, never the secret in a reason
```

- [ ] **Step 1: Write the failing tests** (`// AC: TU-06.2`): `audit_of_pass_fixture_passes_r1_r2_r9_r10_r11_r12`
  (R12 is `NotApplicable` "no `wgpu`" there; a second passing overlay `r12-wgpu-pass` makes it
  `Pass`); then one test per **Fails when** item of R1, R2, R9, R10, R11, R12 in
  `docs/repo-contract.md`, named `r<NN>_fails_when_<case>` (for example
  `r01_fails_when_claude_md_lacks_a_check_command`, `r02_fails_when_a_declared_check_has_no_run`,
  `r09_fails_when_toolchain_is_stable`, `r10_fails_when_gitleaks_finds_a_secret`,
  `r11_fails_when_a_check_concluded_failure`, `r12_fails_when_no_gpu_test`), each asserting
  `Verdict::Fail` and a reason containing the named file, check or setting; plus
  `r11_in_progress_is_reported_not_failed`. R10's fake secret is joined from pieces at test time
  (R-s): the overlay is written by the test, not stored in the repo.
- [ ] **Step 2:** `cargo nextest run -p loom-gate audit_rules` → FAIL.
- [ ] **Step 3:** Implement each module as its contract section says.
- [ ] **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(gate): audit rules for files, checks and secrets` (`Phase: P06`).

### Task 8: Audit rules R3–R8, and the contract document's test

**Files:**
- Create: `crates/loom-gate/src/rules/audit/{r03_required_checks.rs,r04_ac_trace.rs,r05_protected.rs,r06_weakening.rs,r07_forbidden.rs,r08_commits.rs}`,
  `crates/loom-gate/tests/contract_document.rs`, more overlays
- Modify: `crates/loom-gate/src/rules/audit/mod.rs` (six registration lines), `crates/loom-gate/tests/audit_rules.rs`

**Interfaces:**
- Consumes: Task 7's `AuditInput`, `AUDIT_RULES`; `loom_plan::{criteria, PlanningRepo}` for R4;
  `ComponentToml.forbidden_paths` for R7; `git_conventional::Commit::parse` for R8.
- Produces: the full `AUDIT_RULES` (R1–R12).

- [ ] **Step 1: Write the failing tests:** (`// AC: TU-06.2`) the pass fixture passes R3–R8 (R4
  and R7 with a fixture planning repo in `tests/fixtures/planning/`, where story `ED-1` is merged
  and tagged); one test per **Fails when** item of R3–R8's audit cases, including
  `r03_fails_when_loom_check_pinned_to_another_app`, `r03_fails_when_bypass_possible`,
  `r03_classic_protection_only_passes` and `r03_ruleset_only_passes` (risk 3),
  `r04_fails_when_merged_criterion_untagged`, `r05_fails_when_deny_toml_unprotected`,
  `r06_fails_when_disable_names_unknown_rule`, `r07_fails_when_glob_matches_nothing`,
  `r08_fails_when_recent_commit_not_conventional`; `r04_and_r07_not_applicable_without_plan`.
  (`// AC: TU-06.1`) `contract_document_defines_every_rule`: reads `docs/repo-contract.md`
  (path from `CARGO_MANIFEST_DIR`), parses it with `pulldown-cmark`, asserts a heading
  `R<n> <name>` for n = 1..12 whose name equals `RuleId::name()`, each section has a
  `**Check` paragraph and a **Fails when** list, `AUDIT_RULES` has exactly R1..R12 and
  `CONTRACT_RULES` (Task 9; this test lands in Task 8 checking the audit side, and Task 9 adds
  the contract assertion) has exactly R4..R8.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(gate): audit rules for protection, traceability and commits` (`Phase: P06`).

### Task 9: The contract check (R4–R8)

**Files:**
- Create: `crates/loom-gate/src/contract/{mod.rs,input.rs,post.rs}`,
  `crates/loom-gate/src/rules/contract/{mod.rs,r04_ac_trace.rs,r05_protected.rs,r06_weakening.rs,r07_forbidden.rs,r08_commit_form.rs}`,
  `crates/loom-gate/tests/contract_rules.rs`, `crates/loom-gate/tests/fixtures/prs/**`
- Modify: `crates/loom-gate/tests/contract_document.rs` (the contract registry assertion)

**Interfaces:**
- Consumes: Tasks 5–8; the ports.
- Produces:

```rust
pub struct ContractInput { pub repo: RepoId, pub pr: PullRequestFacts, pub merge_base: String, pub changes: Vec<Change>,
                           pub commits: Vec<CommitInfo>, pub base_loom: LoomFiles, pub head_files: Vec<String>,
                           pub run: Option<RunRecord>, pub story_criteria: Option<Vec<String>>, pub project_criteria: BTreeSet<String>,
                           pub forbidden: Vec<String>, pub approved: bool, pub ratchets: Vec<RatchetOutcome>, pub threshold_reasons: Vec<String>,
                           pub protected_touched: Vec<String>,   // paths and "file#table" entries
                           pub head_tags_by_id: BTreeMap<String, Vec<(String, u32)>>, pub changed_file_tags: Vec<Tag> }
pub async fn build_input(checkout: &Checkout, github: &dyn GithubReader, runs: &dyn RunLookup, approvals: &dyn ApprovalLookup,
                         plan: Option<PlanContext<'_>>, repo: &RepoId, pr: u64) -> Result<ContractInput, GateError>; // the one place inputs are built
pub trait ContractRule: Send + Sync { fn id(&self) -> RuleId; fn check(&self, input: &ContractInput) -> RuleResult; }
pub static CONTRACT_RULES: &[&dyn ContractRule];   // R4..R8, one line each
pub fn evaluate(input: &ContractInput) -> Report;
pub fn to_check_run(report: &Report, head_sha: &str) -> CheckRunPost;   // name "loom-contract", title "N of 5 rules pass", summary = report as Markdown
pub async fn post(poster: &dyn CheckPoster, repo: &RepoId, report: &Report, head_sha: &str) -> Result<(), GithubError>;
```

`build_input` fetches `pull/<n>/head` and the base branch into the checkout, computes the merge
base, reads the `.loom/` files **at the base** (§5.3), counts the ratchets at the merge base and
head (R-w), and collects tags. A `.loom/` file that doesn't parse becomes a reason, not an error
(Review Focus 2).

- [ ] **Step 1: Write the failing tests** (`// AC: TU-06.3`): `pass_pr_passes_all_five`; one test
  per contract **Fails when** item of R4–R8 in `docs/repo-contract.md`, named
  `r<NN>_contract_fails_when_<case>` (for example `r04_contract_fails_when_criterion_untagged`,
  `r04_contract_fails_when_unknown_id_in_changed_file`, `r05_contract_fails_when_protected_without_approval`,
  `r05_contract_passes_with_approval_for_this_head`, `r05_contract_fails_with_approval_for_old_head`,
  `r05_contract_fails_when_workspace_lints_table_touched`, `r06_contract_fails_when_ignore_added`,
  `r06_contract_fails_when_test_deleted_without_approval`, `r06_contract_passes_test_deleted_with_approval`,
  `r06_contract_fails_when_floor_lowered`, `r07_contract_fails_when_loom_pr_touches_forbidden`,
  `r07_not_applicable_for_janns_pr`, `r08_contract_fails_when_title_not_conventional`,
  `r08_contract_fails_when_trailer_names_other_run`), each asserting the rule's `Fail`, the
  others' verdicts unchanged, and the reason's named path, id or commit; `r04_no_story_for_janns_pr`
  (R-e); `protected_path_other_case_still_protected` (Review Focus 5);
  `broken_weakening_rule_fails_r6_only` (Review Focus 2); `moved_test_file_passes_r6_and_r4`
  (Review Focus 3); `post_sends_loom_contract_failure_and_success` (through `FakeGithub`:
  name `loom-contract`, the head sha, `success` false/true, the title).
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(gate): the loom-contract check of a pull request` (`Phase: P06`).

### Task 10: The Loom GitHub App client, its live test and its setup guide

**Files:**
- Create: `crates/loom-gate/src/github/{mod.rs,app.rs,facts.rs,checks.rs,error.rs}`,
  `crates/loom-gate/tests/github_app.rs` (wiremock), `crates/loom-gate/tests/app_live.rs`
- Modify: `crates/loom-gate/{Cargo.toml,README.md}`, `Cargo.toml` (`octocrab`, dev `wiremock`)

**Interfaces:**
- Consumes: the ports and fact types.
- Produces:

```rust
pub struct AppConfig { pub app_id: u64, pub key_file: PathBuf, pub api_base: Option<String> }   // api_base: tests only
impl AppConfig { pub fn from_env() -> Result<AppConfig, GithubError>; }                        // LOOM_GITHUB_APP_ID, LOOM_GITHUB_APP_KEY_FILE (R-r)
pub struct AppClient { /* octocrab per installation, cached */ }
impl AppClient { pub fn new(config: &AppConfig) -> Result<AppClient, GithubError>; pub fn app_id(&self) -> u64; }
impl GithubReader for AppClient { … }   impl CheckPoster for AppClient { … }
pub enum GithubError { KeyFile { path, source }, NotInstalled { repo }, Api { status, message }, … }   // never the key's content
```

`repo_facts` reads `GET /repos/{o}/{r}`, `GET /repos/{o}/{r}/rules/branches/{branch}`, `GET
/repos/{o}/{r}/branches/{branch}/protection` (404 → none), `GET
/repos/{o}/{r}/commits/{sha}/check-runs` (paginated), and merges protection into `Protection`
(either source can set a requirement; `bypass_possible` when a ruleset has bypass actors or
classic `enforce_admins` is off while classic is the only source). `post` sends the check run of
spec §5.10.

- [ ] **Step 1: Write the failing tests** (wiremock, `// AC: TU-06.3`):
  `posts_loom_contract_with_installation_token` (the JWT call for the installation, then the
  check-run POST with the expected JSON); `repo_facts_merges_ruleset_and_classic`;
  `repo_facts_without_any_protection`; `not_installed_is_a_typed_error` and
  `missing_key_file_names_the_path_not_the_content` (Review Focus 4); `api_error_carries_status`.
  The live test, `#[ignore = "needs the Loom GitHub App, its key and a sandbox repo; run by hand (decision 0033)"]`:
  `posts_loom_contract_on_the_sandbox_pr` (spec §5.10) and `reads_sandbox_protection`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement.
- [ ] **Step 4:** → PASS; `cargo tree -p loom-gate -i aws-lc-rs` prints nothing; `cargo deny
  --locked check` → PASS (if not: stop and ask Jann, risk 2).
  **Plan change (implementation, 1 Dec 2026, allowed by Jann):** risk 2 was hit: `octocrab`'s
  `jsonwebtoken` 10 pulls `rsa` 0.9 with RUSTSEC-2023-0071. Jann chose to ignore the advisory
  with its reason, in the protected PR #31. The advisory database then flagged more of
  `octocrab`'s tree (`chrono` unmaintained, `crypto-bigint`, `curve25519-dalek`), and Jann chose
  to drop `octocrab`: the client is built on `reqwest` (rustls on `ring`) with typed `serde`
  models, and `jsonwebtoken` 9 signs RS256 on `ring` (decision 0043, PR #34, replacing #31 and
  ruling R-q). `cargo deny --locked check` passes with `deny.toml` unchanged.
- [ ] **Step 5: The setup guide** in `crates/loom-gate/README.md`, section "Setting up the Loom
  GitHub App", written for Jann to follow without reading code (spec §5.10): create the App
  (GitHub → Settings → Developer settings → GitHub Apps → New; name; homepage = the repo URL;
  webhook **off**; permissions: Checks read and write, Contents read, Pull requests read, Metadata
  read, Administration read; "Only on this account"); generate and download the private key;
  note the App id; create a sandbox repo with a PR (one file changed) and install the App on it
  ("Only select repositories"); store the key outside any repo with owner-only permissions; set
  `LOOM_GITHUB_APP_ID`, `LOOM_GITHUB_APP_KEY_FILE`, `LOOM_LIVE_SANDBOX_REPO`,
  `LOOM_LIVE_SANDBOX_PR`; run `cargo nextest run -p loom-gate --run-ignored only app_live`; what
  passing looks like (a `loom-contract` check on the sandbox PR's checks tab, posted by the App);
  installing it on a component repo later; rotating and revoking the key.
- [ ] **Step 6:** Commit `feat(gate): the Loom GitHub App client` (`Phase: P06`).

### Task 11: `loom audit` and `loom contract`

**Files:**
- Create: `crates/loom/src/{audit_cmd.rs,contract_cmd.rs,gate_config.rs}`, `crates/loom/tests/{audit_cli.rs,contract_cli.rs}`
- Modify: `crates/loom/src/{cli.rs,main.rs,lib.rs}`, `crates/loom/Cargo.toml`, `crates/loom/README.md`

**Interfaces:**
- Consumes: `loom_gate::{run_audit, build_input, evaluate, post, AppClient, AppConfig}`.
- Produces: `GateConfig { plan: Option<PathBuf>, data_dir: PathBuf, app: AppConfig }` (R-v);
  `loom audit <repo> [--plan <path>] [--data-dir <path>] [--json]` and `loom contract <repo> <pr>
  [--plan <path>] [--data-dir <path>] [--json] [--post]`; `<repo>` is a component id when
  `--plan` is given, else `owner/name`. Exit 0 all pass or not applicable, 1 a rule fails, 2 the
  repo, the plan or GitHub can't be read (message on stderr through `tracing`/`anyhow`, never the
  key). `RunLookup` and `ApprovalLookup` in the CLI: "none" and "not approved" until P05 and P07
  (logged once as such).

- [ ] **Step 1: Write the failing tests** (`// AC: TU-06.2` for audit, `// AC: TU-06.3` for
  contract): clap parse tests; `audit_cli_exit_0_on_pass_fixture`, `audit_cli_exit_1_names_rule`,
  `audit_cli_exit_2_on_unreadable_repo`, `audit_cli_json_has_every_rule`,
  `contract_cli_exit_1_on_failing_pr`, `audit_cli_without_app_config_exits_2` (Review Focus 4).
  The CLI tests run the library entry (`loom::audit_cmd::run(args, deps)`) with the fakes injected;
  one test runs the binary for the help and exit-code wiring.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** → PASS.
- [ ] **Step 5:** Commit `feat(loom): the audit and contract commands` (`Phase: P06`).

### Task 12: Compliance stories and the widened state sync

**Files:**
- Create: `crates/loom-gate/src/compliance.rs`, `crates/loom/tests/state_sync_compliance.rs`
- Modify: `crates/loom/src/state_sync/{flush.rs,git_ops.rs,mod.rs}`, `crates/loom/README.md`

**Interfaces:**
- Consumes: Task 3 (`render_components`), Task 4 (`ComponentStore`), the audit `Report`.
- Produces:

```rust
pub fn story_key(repo: &PlanningRepo, component: &str) -> String;                   // R-n
pub fn render_story(kind: StoryKind, key: &str, report: &Report, component: &str) -> String; // leaf file text (spec §5.9)
pub fn story_path(component: &str, kind: StoryKind, n: u32) -> String;              // components/<c>/backlog/story-compliance-<kind>-<n>.md
pub fn drop_story(text: &str) -> String;                                            // sets `status: dropped`
```

`StateSync` gains an optional `ComponentStore` (`StateSync::with_components(store)`); a flush then
also renders component mirrors, writes recorded stories (spec §5.11: only where no file exists; if
the file exists **with the recorded text**, it is taken as pushed and recorded; else the next free
`n`), drops passed stories whose blob matches, and records blob and time after the push.
`git_ops::check_only_state` becomes `check_allowed(staged, allowed: &Allowed)` with the three
allowed kinds of §5.11; `stage_state` also stages exactly the allowed story paths. P02's crash
points stay as they are; no new crash point.

- [ ] **Step 1: Write the failing tests** (`// AC: TU-06.4`): `render_story_passes_plan_check`
  (both kinds, written into a fixture planning repo; `loom plan check` reports nothing);
  `story_key_uses_most_common_prefix`, `story_key_falls_back_to_component_id`;
  `flush_pushes_component_mirror_and_story`; `flush_takes_next_number_when_path_taken`;
  `flush_after_crash_finds_its_own_pushed_story` (file already on the remote with the recorded
  text → recorded, no second file); `flush_drops_untouched_passed_story`;
  `flush_leaves_a_story_jann_edited`; `flush_refuses_any_other_path` (`SyncError::OutsideState`).
  P02's sync and crash tests still pass unchanged.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** `cargo nextest run -p loom` → PASS.
- [ ] **Step 5:** Commit `feat(loom): push compliance stories and mirror component state` (`Phase: P06`).

### Task 13: The audit task and drift handling

**Files:**
- Create: `crates/loom/src/audit_task/{mod.rs,schedule.rs,drift.rs}`, `crates/loom/tests/audit_task.rs`
- Modify: `crates/loom/src/lib.rs`, `crates/loom/README.md`

**Interfaces:**
- Consumes: Tasks 4, 7–8, 11, 12; `state_sync::Clock`.
- Produces:

```rust
pub struct AuditConfig { pub nightly_at: time::Time, pub paused_poll: Duration }   // defaults 03:00 UTC, 5 min (R-v)
pub struct AuditTask { /* plan path, data dir, ComponentStore, StateStore, Arc<dyn GithubReader>, Clock, app id */ }
impl AuditTask {
    pub async fn run(&self, cancel: CancellationToken) -> Result<(), AuditTaskError>;   // nightly + paused poll loop
    pub async fn audit_component(&self, component: &str) -> Result<DriftOutcome, AuditTaskError>; // one audit + drift handling (spec §5.8)
}
pub enum DriftOutcome { Passed { cleared: bool, dropped: usize }, Drift { rules: BTreeSet<String>, opened: Vec<StoryKind> } }
```

Drift handling (spec §5.8, R-l, R-m, R-o, R-p): fail → `Pause(Drift{rules})` with idempotency key
`audit:<component>:<head sha>`; R3 failing → a `Settings` story; any other failing rule → a
`Files` story; a story whose state in P02's store is `merged` (or dropped) is closed `Final` first,
so a new one may open. Pass → `Clear(Drift)`; open stories closed `Passed`; a `Files` story only
when its story state is `queued` or absent (R-p). The paused poll runs `git ls-remote` on each
drift-paused component's default branch and audits on a new head.

- [ ] **Step 1: Write the failing test** `nightly_drift_pauses_and_pushes_stories_then_clears`
  (`// AC: TU-06.4`), paused tokio clock, throwaway database, a local bare planning remote and
  two fixture component repos with fake GitHub facts: before 03:00 nothing runs; at 03:00 the
  component whose protection drifted (R3) and the one whose declared check has no run (R2) are
  `Paused{Drift}`; after a flush the remote has one draft settings story and one `loom: ready`
  files story, both passing `loom plan check`; `may_start` is false for `Other` and true for
  `Compliance`; a second night pushes nothing new; the fixtures are repaired and a new head is
  pushed; within one `paused_poll` the pause clears, the settings story is dropped in git and the
  status is `Active`. Then `merged_story_with_audit_still_failing_opens_a_new_one`,
  `passed_audit_leaves_a_files_story_with_a_run_under_way`.
- [ ] **Step 2:** → FAIL. **Step 3:** Implement. **Step 4:** `cargo nextest run -p loom` → PASS.
- [ ] **Step 5:** Commit `feat(loom): the nightly audit pauses drifted components` (`Phase: P06`).

### Task 14: READMEs, the full gate, the trial record, the PR

**Files:**
- Modify: `crates/{loom-core,loom-plan,loom-store,loom-gate,loom}/README.md` (what P06 added,
  the interfaces of spec §7), `docs/trial/P06-repo-contract-and-audit.md` (step 2: tokens, cost,
  wall time, plan gaps, plan changes)

- [ ] **Step 1:** Wait until Task 1's gate PR has merged (the test jobs need gitleaks); merge
  `origin/main`.
- [ ] **Step 2:** `cargo xtask gate` → every part passes; read the table (hard rule 6).
- [ ] **Step 3:** Run `cargo run -p loom -- audit FPGSchiba/theos-loom --data-dir <tmp>` only if
  Jann has set up the App by now; paste the report into the PR as information (R-d: R3 fails until
  P07). Otherwise say so in the PR.
- [ ] **Step 4:** Commit `docs(gate): P06 in the crate READMEs and the trial record` (`Phase: P06`),
  push, open the PR `feat(gate): the repo contract and audit (P06)` with the template filled, every
  `Ruling:` listed, the link to the trial record, and a line that the App setup guide is in
  `crates/loom-gate/README.md`. Auto-merge comes after the review step, not now.

---

## Rulings made while planning

- **Ruling: R4's audit side needs the merged stories, which come from P02's `StateStore` current
  state** (`PlanContext.merged_stories`), not from git. — It's where story state lives (T6). —
  Cost if wrong: none; P05 fills the store.
- **Ruling: the ports return a boxed future** (`BoxFuture`, as `loom::state_sync` does), not
  `async fn` in traits, so they work as `&dyn`. — One pattern in the workspace. — Cost: none.
- **Ruling: the App client is tested with `wiremock`** against octocrab's configurable base URL. —
  The live test is ignored, and `loom-gate`'s 80 % coverage floor still needs the client covered.
  — Cost: a dev-dependency.
- **Ruling: fixture repos are built at test time from plain files plus overlays** (spec §5.13), and
  R10's secret is joined at test time (R-s), so theos-loom's own `secrets` part never sees one. —
  Cost: none.
