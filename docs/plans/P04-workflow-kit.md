# P04 · Workflow kit — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to
> implement this plan task-by-task, in a fresh session (`CLAUDE.md`). Steps use checkbox
> (`- [ ]`) syntax for tracking.

**Goal:** Jann's BMad fork `FPGSchiba/bmad-method` becomes the pinned workflow kit (`loom-kit`
plugin: BMad v7.0.0 without its implementation skills, superpowers copied in, an unattended
overlay per role), and Loom gets the contract, hooks and checks that make the overlay hold in code
(`loom kit …`), with every TU-04 AC proven against the pinned kit and no model.

**Architecture:** Two repos. The fork holds only content and one-line hook shims. All logic is
Rust in theos-loom: the contract types in `loom-core::kit`; path patterns, briefs and key
assignment in `loom-plan`; the version check, per-run env and mounts, hooks, checks, the dispatch
log and provisioning in `loom-run`; the `loom kit` subcommands in the `loom` binary. Tests clone
the pinned kit and assert on its files and on `loom kit` outputs for fixture hook inputs.

**Tech Stack:** Rust 1.99.1 (edition 2024); existing workspace crates (`serde`, `serde_json`,
`schemars`, `toml`, `clap`, `thiserror`, `tracing`, `tokio`, `tempfile`); new: `rmcp` (dev-only,
the stub decider of the live test). Fork: Markdown, TOML, JSON, Bash, upstream's Python tooling
(`uv`, `pytest`). External CLIs: `git`, `gh`, `uv`.

**Spec:** `docs/specs/phases/P04-workflow-kit.md` (approved by Jann, 29 Nov 2026). Read it whole
before the first task: §4 holds the decisions D1–D6 and the rulings R-a to R-u that bind every task, §5
the design, §6 the proof per AC. Decisions 0027–0030. Umbrella §2.1, §3.1–3.2, §4 (version 9).
P03's spec §5 (`RunSpec`, `loom-run::kit`, the launcher).

**Order:** Task A1, then B0 (so Jann can merge the companion early), then A2–A6 and B1–B13 (Part B
needs the fork branch only from B11 on), then B14.

**Before Part B:** the phase spec and decisions reach `main` through their own spec PR (`docs/**`
is protected). Merge `origin/main` into this branch first, so `ac-trace` can read the phase's ACs.

---

## Files and areas P04 touches

**Fork `FPGSchiba/bmad-method`** (new repo, local clone `D:\Projects\bmad-method`, branch
`loom-kit-1.0.0`; every fork PR waits for Jann, D5):
- Create: `.claude-plugin/plugin.json`, `.claude-plugin/marketplace.json`, `kit.toml`,
  `vendor/superpowers/**`, `overlay/{common,slicer,refiner,implementer}.md`, `hooks/hooks.json`,
  `hooks/run-hook.cmd`, `scripts/superpowers.sh`, `.github/workflows/kit.yaml`.
- Modify: `README.md` (new top section), `skills/method/bmod-method/{bmod.toml,retired.toml,roster.toml}`,
  `skills/core-tools/bmad/assets/modules.toml`, the `bmad` agent's routing and help files,
  `skills/method/bmad-agent-po/assets/{ticket-template.md,tickets-template.toml}`, upstream
  validators and tests that list the removed skills.
- Delete: `skills/method/{bmad-agent-dev,bmad-build,bmad-build-auto,bmad-code-review,bmad-qa-generate-e2e-tests,bmad-walkthrough}/`
  and their `evals/method/<skill>/`; `.github/workflows/{coderabbit-review,discord,docs,retarget-pr}.yaml`.

**theos-loom, companion PR** (protected, branch `gate/uv-for-kit-tests`, waits for Jann):
`gate/tools.toml` (`uv` pin), `.github/workflows/*` (install `uv` in the `test` and `coverage`
jobs), `xtask` tools check if it lists tools explicitly.

**theos-loom, implementation PR** (`phase/P04-workflow-kit`; no protected path):
- `crates/loom-core/src/kit/{mod,role,brief,decider}.rs`, `crates/loom-core/src/lib.rs`
- `crates/loom-plan/src/{paths,brief,keys}.rs`, `crates/loom-plan/src/check/bad_path_pattern.rs`,
  `crates/loom-plan/src/check/mod.rs`, `crates/loom-plan/src/finding.rs`, `crates/loom-plan/src/lib.rs`,
  `crates/loom-plan/schemas/*` (regenerated), `crates/loom-plan/tests/{paths,brief,keys}.rs`
- `crates/loom-run/src/{kit,config,dispatch,provision}.rs`, `crates/loom-run/src/hook/{mod,session_start,pre_tool_use,stop}.rs`,
  `crates/loom-run/src/check/{mod,refiner,implementer,slicer}.rs`, `crates/loom-run/src/runner/run.rs`,
  `crates/loom-run/src/launcher/{mod,podman,local}.rs`, `crates/loom-run/src/lib.rs`,
  `crates/loom-run/Cargo.toml` (+ `loom-plan`; dev `rmcp`)
- `crates/loom-core/src/run/event.rs` (`Kit.kit_version`)
- `crates/loom/src/{cli,main}.rs`, `crates/loom/src/kit_cmd.rs`, `crates/loom/Cargo.toml` (+ `loom-run`, `loom-core`)
- Tests and fixtures: `crates/loom-run/tests/kit_*.rs`, `crates/loom-run/tests/fixtures/{kit.toml,hooks/,work/}`,
  `crates/loom-plan/tests/fixtures/kit-sandbox/`, `crates/loom/tests/kit_cmd.rs`
- READMEs: `crates/loom-run/README.md`, `crates/loom-plan/README.md`, `crates/loom-core/README.md`
- `Cargo.lock`; root `Cargo.toml` `[workspace.dependencies]` only (`rmcp`)

**If `cargo deny` refuses `rmcp` or a crate it pulls in, stop and ask Jann**: `deny.toml` is
protected and never changes in this PR.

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

Phase constants (spec): plugin name `loom-kit`; kit version `1.0.0`, tag `kit-v1.0.0`; upstream
base `v7.0.0`; superpowers tag `v7.0.2`; decider tool `mcp__loom__ask_decider`; env
`LOOM_ROLE`, `LOOM_BRIEF`; disallowed tools `AskUserQuestion`, `EnterPlanMode`, `ExitPlanMode`;
stop-hook blocks per run: 3; overlay file limit 8,000 characters, hook output limit 10,000;
default paths `docs/specs/stories/{story}.md`, `docs/plans/{story}.md`; dispatch log
`.git/loom/dispatches.jsonl`; block counter `.git/loom/stop-blocks`.

## Acceptance criteria (umbrella §9 P04, verbatim)

**TU-04 BMad fork and unattended overlay**
- TU-04.1 The fork is based on the latest stable upstream tag. Its README lists every change
  from upstream.
- TU-04.2 The PO's epic and story templates, and the slicer's output, produce files that pass
  `loom plan check`.
- TU-04.3 BMad's implementation skills are removed from the kit's install. A planning session
  that asks for them is pointed to Loom.
- TU-04.4 The overlay routes every question and approval of brainstorming and writing-plans to
  `ask_decider`. No skill in a worker ever waits for a human.
- TU-04.5 The kit has a version, and a worker's activity log shows it.
- TU-04.6 The refiner writes the design and the plan to the paths of §4, with the story's ACs
  copied verbatim into the plan. The implementer has no whole-branch review loop and finishes
  with a PR.

## Review Focus

- **Hook input that isn't what we expect** (missing `tool_name`, unknown tool, malformed JSON,
  empty stdin): `loom kit hook` must never crash into a silent allow in worker mode. Expected: a
  malformed input in worker mode denies (pre-tool-use) or blocks (stop) with the parse error as
  the reason; without `LOOM_ROLE` it prints nothing and exits 0. Tests in Task B7.
- **A brief that doesn't match the work tree** (paths outside the clone, `..`, absolute paths, a
  brief of another role): the refiner check must refuse a path that leaves the work tree and
  report a role mismatch, not read files outside. Tests in Task B6.
- **CRLF and trailing spaces in plans written on Windows**: a criterion copied verbatim but saved
  with CRLF must still match (R-k normalises trailing spaces and line endings only). Test in Task B6.
- **Two new stories in one slicing, in different epics with different prefixes, and a key gap**
  (`ED-3`, `ED-7` exist): keys continue after the highest (`ED-8`, `ED-9`), never fill gaps, and
  each epic's stories take that epic's prefix. Test in Task B3.
- **A stop hook that would loop forever** (`stop_hook_active: true` repeatedly, the check never
  passing): after 3 blocks the hook allows the end, and the counter survives between hook calls
  but not between runs (it lives in the clone). Test in Task B7.

---

## Shared vocabulary (the types tasks hand to each other)

`loom_core::kit` (Task B1):

```rust
pub const ENV_ROLE: &str = "LOOM_ROLE";
pub const ENV_BRIEF: &str = "LOOM_BRIEF";
pub const DECIDER_TOOL: &str = "mcp__loom__ask_decider";
pub const WORKER_DISALLOWED_TOOLS: [&str; 3] = ["AskUserQuestion", "EnterPlanMode", "ExitPlanMode"];
pub const BRIEF_FORMAT: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Role { Slicer, Refiner, Implementer }       // + FromStr, Display ("slicer", …)

pub struct Brief {                                   // serde, deny_unknown_fields, JsonSchema
    pub format: u32,
    pub role: Role,
    pub story: Option<BriefStory>,                   // refiner, implementer
    pub design_path: Option<String>,                 // repo-relative, refiner and implementer
    pub plan_path: Option<String>,
    pub output_dir: Option<String>,                  // slicer: absolute path in the container
    pub epic: Option<String>,                        // slicer: repo-relative epic folder
    pub decider_tool: String,                        // DECIDER_TOOL
}
pub struct BriefStory { pub key: String, pub title: String, pub file: String, pub criteria: Vec<BriefCriterion> }
pub struct BriefCriterion { pub id: String /* "ED-12.3" */, pub text: String }

pub enum AskKind { Question, Approval }
pub struct AskOption { pub label: String, pub consequence: String }
pub struct AskDecider { pub kind: AskKind, pub question: String, pub context: String,
    pub options: Vec<AskOption>, pub recommendation: Option<String>, pub reason: Option<String>,
    pub document: Option<String> }
pub enum Outcome { Answered, Approved, Returned, Escalated }
pub enum DecidedBy { Decider, StandIn, Jann }
pub struct DeciderReply { pub outcome: Outcome, pub answer: String, pub reasons: Vec<String>,
    pub decided_by: DecidedBy }
```

`loom_run::check` (Task B6): `pub struct Failure { pub what: String }`;
`pub fn run(role: Role, brief: &Brief, work: &Path) -> Result<Report, CheckError>` with
`pub struct Report { pub failures: Vec<Failure>, pub notes: Vec<String> }` (notes: the dispatch
summary line for the implementer).

`loom_run::dispatch` (Task B5): `pub enum Template { TaskImplementer, TaskReviewer, ReReview, FinalReviewer, Other }`,
`pub fn classify(prompt: &str, markers: &Markers) -> Template`, `pub struct Markers` loaded from
the kit dir (`Markers::from_kit(kit: &Path) -> Result<Markers, DispatchError>`),
`pub fn append(work: &Path, entry: &Entry) -> io::Result<()>`, `pub fn read(work: &Path) -> io::Result<Vec<Entry>>`,
`pub struct Entry { pub role: Role, pub template: Template, pub allowed: bool, pub at: String /* RFC 3339 */ }`.

---

## Part A: the fork

The fork's tasks run in `D:\Projects\bmad-method` (a clone, not a theos-loom worktree; one
writer). Commits there follow Conventional Commits with the Claude trailers; no `Phase:` footer
(the fork has no gate for it).

### Task A1: Create the fork and its first PR branch

Jann gave the go-ahead with the plan approval (decision 0030). This is the only task that creates
something on GitHub outside theos-loom.

- [ ] **Step 1:** `gh repo create FPGSchiba/bmad-method --public --description "Jann's BMad fork: the Loom workflow kit"`.
  Expected: the repo exists and is empty.
- [ ] **Step 2:** `git clone https://github.com/bmad-code-org/BMAD-METHOD D:\Projects\bmad-method`,
  then in it: `git remote rename origin upstream`, `git remote add origin https://github.com/FPGSchiba/bmad-method`,
  `git checkout -B main v7.0.0`, `git push origin main`, `git push origin refs/tags/v7.0.0`.
  Expected: `git rev-parse origin/main` equals `git rev-parse v7.0.0^{commit}`.
- [ ] **Step 3:** Protect `main` with `gh api -X PUT repos/FPGSchiba/bmad-method/branches/main/protection`:
  pull request required (0 approvals; Jann merges himself), no force pushes, no deletions,
  required status checks: the jobs of `quality.yaml` and `kit.yaml` (add them by name after
  Task A2's first CI run shows the exact names; until then require the PR only). Expected:
  `gh api repos/FPGSchiba/bmad-method/branches/main/protection` shows it.
- [ ] **Step 4:** `git checkout -b loom-kit-1.0.0` (no `/`: P03 refuses it in a kit version, and the tests pin this branch until the tag exists); delete `.github/workflows/{coderabbit-review,discord,docs,retarget-pr}.yaml`
  (R-p: they publish or need upstream's secrets). Commit `ci: drop upstream's publishing workflows`.

### Task A2: Plugin manifest, `kit.toml` and the superpowers copy

**Files:** create `.claude-plugin/plugin.json`, `.claude-plugin/marketplace.json`, `kit.toml`,
`scripts/superpowers.sh`, `vendor/superpowers/**`, `.github/workflows/kit.yaml`.

- [ ] **Step 1:** `kit.toml`:
  ```toml
  [upstream]
  bmad = "v7.0.0"
  [vendor]
  superpowers = "v7.0.2"
  superpowers_repo = "https://github.com/obra/superpowers"
  ```
- [ ] **Step 2:** `scripts/superpowers.sh sync|check` (Bash, `set -euo pipefail`; reads `kit.toml`
  with a `sed`/`grep` line match, it is flat): clone the tag with `--depth 1` into a temp dir; copy
  its `skills/` and `LICENSE` into a temp target; in every `*.md` under the copied `skills/`,
  replace `superpowers:` with `loom-kit:` (D2, question 9) and nothing else; fail if any copied
  skill folder name equals a skill folder name under `skills/*/` (name clash, spec §8). `sync`
  replaces `vendor/superpowers/` with the target; `check` runs `diff -r` against it and exits 1 on
  any difference, printing it.
- [ ] **Step 3:** Run `scripts/superpowers.sh sync`, then `scripts/superpowers.sh check`. Expected:
  `check` exits 0; `grep -r "superpowers:" vendor/superpowers/skills` finds nothing;
  `vendor/superpowers/LICENSE` is MIT.
- [ ] **Step 4:** `.claude-plugin/plugin.json`: `name` `loom-kit`, `version` `1.0.0`, `description`,
  `license` `MIT`, `repository`, `skills`: `["./skills/core-tools/", "./skills/method/",
  "./skills/toolsmith/", "./vendor/superpowers/skills/"]` (R-b), `hooks` left to the default
  `hooks/hooks.json`. `marketplace.json`: one plugin `loom-kit`, source `./` (R-r).
- [ ] **Step 5:** `.github/workflows/kit.yaml`: on `pull_request` and `push` to `main`, ubuntu,
  one job `superpowers-copy` running `bash scripts/superpowers.sh check`.
- [ ] **Step 6:** Commit `feat: load the kit as the loom-kit plugin, with superpowers v7.0.2`.

### Task A3: Remove BMad's implementation skills (TU-04.3)

**Files:** see "Files and areas" (removals, `bmod.toml`, `retired.toml`, `roster.toml`,
`modules.toml`, the `bmad` agent's routing and help, validators and tests).

- [ ] **Step 1:** `git rm -r` the six skill folders of R-c and their `evals/method/<skill>/` folders.
- [ ] **Step 2:** `retired.toml`: append the six names to `removed`, with a comment line
  `# Removed in the Loom kit: building runs in Loom.`. `roster.toml`: remove the
  `bmad-agent-dev` member and every group reference to it. `bmod.toml`: drop the six from
  `skills` and from `tour_highlights` entries (drop an entry left empty); `update_source` and
  `required_skills[].source` become `plugin:loom-kit`; rewrite the `post_install_message` sentence
  that lists Amelia and "build" so it names Loom for building. `skills/core-tools/bmad/assets/modules.toml`:
  every module's source becomes `plugin:loom-kit`. Read `skills/core-tools/bmad/scripts/setup.py`
  first to confirm the `plugin:` source kind's exact spelling and that it never fetches.
- [ ] **Step 3:** Find where the `bmad` agent routes requests (its `SKILL.md`, `customize.toml`,
  `skills/method/bmod-method/help/**`; `grep -rn "bmad-build\|Amelia\|bmad-code-review" skills`).
  Replace each route to a removed skill with the pointer of R-c, verbatim: "In this kit, building
  runs in Loom: mark the epic or story `loom: ready` in the planning repo." Leave no reference to
  a removed skill outside `retired.toml` and the README's change list.
- [ ] **Step 4:** Run upstream's quality gate as `quality.yaml` runs it (read the workflow; at
  v7.0.0 it runs `uv run tools/quality.py` and `uv run pytest`). Fix tests and validators that
  list the removed skills (for example `tools/tests/test_bmad_help_eval_table.py`, parity checks in
  `tools/validate_skills.py`) by removing those entries only. Never delete a test that checks
  something else. Expected: the gate passes.
- [ ] **Step 5:** Commit `feat: remove the implementation skills; building runs in Loom`.

### Task A4: Loom's keys in the PO's templates (TU-04.2)

- [ ] **Step 1:** `skills/method/bmad-agent-po/assets/ticket-template.md`: after `risk:`, add the
  commented lines (R-n), in the template's own comment style:
  ```yaml
  # Loom (ignored by BMad's tools): key: ED-12 (project-unique: letters, dash, number; on every epic and story)
  # loom: ready | paused (absent = draft); needs: [EN-4] (prerequisites in other components, by key)
  # origin: sliced (only on stories the Loom slicer wrote)
  ```
  `tickets-template.toml`: document the optional entry key `loom` (`ready` or `paused`) in its
  comments, beside `refine`.
- [ ] **Step 2:** Run upstream's quality gate (Task A3 Step 4). Expected: passes. Commit
  `feat: carry Loom's keys in the PO's templates`.

### Task A5: The overlay and the hook shims (TU-04.4, TU-04.6)

**Files:** create `overlay/{common,slicer,refiner,implementer}.md`, `hooks/hooks.json`,
`hooks/run-hook.cmd`.

- [ ] **Step 1:** Write the four overlay files with exactly the rules of spec §5.3; each under
  8,000 characters (`wc -m`). They name the tool as `mcp__loom__ask_decider`, the kinds
  `question` and `approval`, the outcomes `answered`, `approved`, `returned`, `escalated`, and the
  plan format `<id> <text>`. `implementer.md` contains the sentence "Skip the final whole-branch
  review of subagent-driven-development: Loom's review service runs it." and "Finish with
  finishing-a-development-branch's option to push and create a pull request; do not enable
  auto-merge."
- [ ] **Step 2:** `hooks/run-hook.cmd`: superpowers' polyglot pattern (read
  `vendor/superpowers` upstream's `hooks/run-hook.cmd` at v7.0.2 for the shape). Behaviour (R-o):
  argument `<event>` ∈ `session-start | pre-tool-use | stop`; if `LOOM_ROLE` is empty, exit 0 with
  no output; else if `loom` is on `PATH`, exec `loom kit hook <event>` with stdin passed through
  and `CLAUDE_PLUGIN_ROOT` kept; else print, for `pre-tool-use`, the deny JSON with reason
  "loom is missing in this worker image", for `stop`, `{"decision":"block","reason":"loom is
  missing in this worker image"}`, and for `session-start` that reason as plain text; exit 0.
- [ ] **Step 3:** `hooks/hooks.json`: `SessionStart` (matcher `startup|clear|compact`),
  `PreToolUse` (matcher `AskUserQuestion|EnterPlanMode|ExitPlanMode|Skill|Agent|Task`), `Stop`;
  each runs `"${CLAUDE_PLUGIN_ROOT}/hooks/run-hook.cmd" <event>` with the `shell`/`powershell`
  fields superpowers uses.
- [ ] **Step 4:** Commit `feat: the unattended overlay and its hook shims`.

### Task A6: README, version and the fork PR (TU-04.1, TU-04.5)

- [ ] **Step 1:** README: new top section of spec §5.2. Its "Changes from upstream" list has one
  line per changed path or glob, relative to `v7.0.0`, formatted `` - `<path or glob>`: <why> ``.
  Produce it from `git diff --name-status v7.0.0..HEAD` and group with globs
  (`vendor/superpowers/**`, `skills/method/bmad-build/**`, …). Every changed path must match a
  line and every line a changed path (Task B11 tests exactly that).
- [ ] **Step 2:** Push `loom-kit-1.0.0`; open the PR `feat: loom kit 1.0.0` with a body listing the
  changes and "Waits for Jann (decision 0030); never auto-merge." Expected: `quality.yaml` and
  `kit.yaml` pass; add their job names as required checks (Task A1 Step 3).
- [ ] **Step 3:** Record the PR URL in `docs/trial/P04-workflow-kit.md` (Step 2 of the trial).
  Later fixes go on the same branch. The tag waits for Jann's merge (Task B14).

---

## Part B: theos-loom

### Task B0: The companion PR (`uv` in the gate)

Do this first on a separate branch `gate/uv-for-kit-tests` from `origin/main`, in its own worktree
(`.worktrees/gate-uv-for-kit-tests`), so Jann can merge it while the rest proceeds.

- [ ] **Step 1:** Add `uv = "<latest stable at implementation time>"` to `gate/tools.toml` and the
  install step in the CI jobs that run `test` and `coverage` (astral's official installer action,
  pinned by commit SHA like the other actions there). If `cargo xtask tools` checks every
  `[tools]` entry, extend it for `uv --version`. Run `cargo xtask gate`; read the output.
- [ ] **Step 2:** PR `ci(gate): pin uv for the kit tests (gate)` with `Phase: P04` footer, body:
  "Protected: waits for Jann. Needed by P04's TU-04.2 test, which runs the PO's `tickets.py`."
  Do not enable auto-merge.

### Task B1: The kit contract in `loom-core`

**Files:** create `crates/loom-core/src/kit/{mod,role,brief,decider}.rs`; modify `lib.rs`.
**Produces:** everything under "Shared vocabulary" for `loom_core::kit`.

- [ ] **Step 1: tests** in each module: `role_round_trips_kebab_case` (`"refiner"` ⇄
  `Role::Refiner`, `"x".parse::<Role>()` is an error); `brief_refuses_unknown_fields`;
  `brief_round_trips_a_refiner_brief`; `decider_reply_reads_outcomes` (`"escalated"` →
  `Outcome::Escalated`, `"stand-in"` → `DecidedBy::StandIn`); `worker_disallowed_tools_are_the_three`
  (`// AC: TU-04.4`).
- [ ] **Step 2:** run `cargo nextest run -p loom-core kit` → FAIL (missing module).
- [ ] **Step 3:** implement the types and constants exactly as in "Shared vocabulary"; every
  struct `#[serde(deny_unknown_fields)]` and `JsonSchema`; `pub fn schemas() -> Vec<(&'static str, schemars::Schema)>`
  returning `brief`, `ask-decider`, `decider-reply`.
- [ ] **Step 4:** run → PASS. **Step 5:** commit `feat(core): the workflow kit's contract (P04)`.

### Task B2: Design and plan path patterns (`loom-plan::paths`)

**Produces:** `pub fn expand(pattern: &str, key: &str, slug: &str) -> Result<String, PathPatternError>`;
`pub fn slug_of(stem: &str) -> &str` (strips `story-`, `spike-`, `bug-`);
`pub const DEFAULT_SPEC_PATH: &str = "docs/specs/stories/{story}.md"`;
`pub const DEFAULT_PLAN_PATH: &str = "docs/plans/{story}.md"`; new `Rule::BadPathPattern`
(`bad-path-pattern`) and its check module.

- [ ] **Step 1: tests** (`crates/loom-plan/tests/paths.rs`, `// AC: TU-04.6`): default
  `expand(DEFAULT_SPEC_PATH, "ED-12", "add-item")` = `docs/specs/stories/ED-12-add-item.md`;
  `{key}` and `{slug}` alone; `docs/specs/phases/{story}.md` (the editor's layout); unknown
  `{name}` → error naming it; an unclosed `{` → error; a result that is absolute or contains `..`
  → error. Check test: a `component.toml` with `spec_path = "docs/{nope}.md"` → one
  `bad-path-pattern` error naming the file and the placeholder; the defaults → none.
- [ ] **Step 2:** run → FAIL. **Step 3:** implement; register the check with one line in
  `check/mod.rs`; regenerate schemas only if a model changed (it doesn't). **Step 4:** run →
  PASS. **Step 5:** commit `feat(plan): design and plan path patterns (P04)`.

### Task B3: Keys for sliced stories (`loom-plan::keys`, TU-04.2)

**Produces:** `pub fn assign(repo_root: &Path) -> Result<Vec<Assigned>, KeysError>`,
`pub struct Assigned { pub path: String, pub key: String }`.

Rules (R-m): read the tree with `loom_plan::read`; a "new story" is a story file with no `key`;
its epic's key gives the prefix (`ED-4` → `ED`); the next number is one more than the highest
number of any key with that prefix in the whole project (epics and stories), across all
assignments of this call, in build order; insert `key: <KEY>` and `origin: sliced` as two lines at
the end of the front matter, changing no other byte. An epic without a key → `KeysError::EpicWithoutKey { epic }`.

- [ ] **Step 1: tests** (`crates/loom-plan/tests/keys.rs`, fixture trees under
  `tests/fixtures/keys/`, `// AC: TU-04.2`): two new stories in epic `ED-4` with `ED-3`, `ED-7`
  existing → `ED-8`, `ED-9` in build order; two epics `ED-4` and `EN-2` → each its own prefix; a
  story that already has a key is untouched (file bytes equal); the rest of each file is byte-equal
  apart from the two lines; after `assign`, `loom_plan::check` on the tree reports no
  `missing-key` finding; an epic without a key → the error.
- [ ] **Step 2:** run → FAIL. **Step 3:** implement (line insert before the closing `---`; no
  YAML re-serialisation). **Step 4:** PASS. **Step 5:** commit `feat(plan): keys for sliced stories (P04)`.

### Task B4: The brief (`loom-plan::brief`)

**Consumes:** Task B1 types, Task B2 `expand`/`slug_of`. **Produces:**
`pub fn for_story(repo: &PlanningRepo, key: &str, role: Role) -> Result<Brief, BriefError>`
(refiner, implementer) and `pub fn for_slicer(repo: &PlanningRepo, epic_key: &str, output_dir: &str) -> Result<Brief, BriefError>`.

- [ ] **Step 1: tests** (`crates/loom-plan/tests/brief.rs`, on P01's `valid/` fixture,
  `// AC: TU-04.6`): a refiner brief for a story with two criteria has `criteria[0].id == "<KEY>.1"`
  and `text` equal to `Criterion::text` of the parser, and design/plan paths from the defaults; a
  component with `spec_path`/`plan_path` uses them; an unknown key → `BriefError::UnknownStory`; a
  story without a file → `BriefError::NoCriteria`; the slicer brief names the epic folder and
  output dir; `decider_tool == DECIDER_TOOL`.
- [ ] **Step 2–5:** FAIL, implement, PASS, commit `feat(plan): build a worker's brief (P04)`.

### Task B5: Subagent dispatches (`loom-run::dispatch`, R-u)

**Produces:** see "Shared vocabulary". Markers are read at run time from the kit's copies of the
four templates:
`vendor/superpowers/skills/subagent-driven-development/{implementer-prompt.md,task-reviewer-prompt.md,re-review-prompt.md}`
and `vendor/superpowers/skills/requesting-code-review/code-reviewer.md`. The builder picks the
marker rule (one or two distinctive lines per file) so that the four are pairwise distinct;
`classify` returns the template whose marker occurs in the prompt, `FinalReviewer` first.

- [ ] **Step 1: tests** (unit, with a fixture kit dir holding the four files copied from
  superpowers v7.0.2): a prompt built by pasting each template with filled placeholders classifies
  to its template; an unrelated prompt → `Other`; `append` then `read` round-trips two entries;
  `read` of a missing log → empty. Behaviour test against the pinned kit (Task B11):
  `markers_match_the_pinned_kit` (`// AC: TU-04.6`).
- [ ] **Step 2–5:** FAIL, implement (log is JSON lines under `<work>/.git/loom/`, created on
  first append), PASS, commit `feat(run): classify and log subagent dispatches (P04)`.

### Task B6: Role checks (`loom-run::check`)

**Consumes:** Brief, `loom_plan::{read, check}`, `dispatch::read`. **Produces:** `check::run` (see
vocabulary), `CheckError` (unreadable brief, role mismatch, path outside the work tree, git/gh
failure).

- **refiner** (R-k): files at `design_path` and `plan_path` exist inside `work`; `git status
  --porcelain -- <paths>` is empty and `git log -1 -- <path>` finds a commit for each; for every
  criterion, the plan contains `<id> ` followed by `text`, comparing after normalising CRLF to LF,
  trailing spaces and leading indentation per line. One `Failure` per missing item, naming it
  (`"plan lacks ED-12.2 verbatim"`, `"design not committed: <path>"`).
- **implementer** (R-l, R-u): `git status --porcelain` empty; `git rev-parse @{u}` equals `HEAD`;
  `gh pr view --json state,headRefName` → `state == "OPEN"`; the dispatch log has no allowed
  `FinalReviewer`. `notes` gets one line: `"per-task reviews: <n>, final review: none, <b> blocked, other: <o>"`.
- **slicer** (R-m): `loom_plan::read(output_dir)` + `check`: no `Error` finding; every story in
  the brief's epic has a key; every story file new against the planning copy has `origin: sliced`.

- [ ] **Step 1: tests** (`crates/loom-run/tests/kit_checks.rs`; fixtures built in temp git repos
  by helper fns; a fake `gh` script on `PATH` printing a fixture JSON; `// AC: TU-04.6` for
  refiner and implementer, `// AC: TU-04.2` for slicer): refiner passes at default paths and at
  custom ones; fails for missing design, uncommitted plan, a missing criterion, a paraphrased one
  (one word changed), each with its message; passes for a CRLF copy; refuses `design_path =
  "../x.md"` with `CheckError::OutsideWork`; a slicer brief given with `Role::Refiner` →
  `CheckError::RoleMismatch`. Implementer passes with clean, pushed, open PR, log with 2 task
  reviewers; fails without upstream, with `state: "CLOSED"`, with an allowed `FinalReviewer` in
  the log; the note line is exact. Slicer passes on a sliced fixture output; fails on a story
  without criteria in a ready epic.
- [ ] **Step 2–5:** FAIL, implement (git and gh via `tokio::process` or `std::process`, T5),
  PASS, commit `feat(run): the end-of-run checks per role (P04)`.

### Task B7: Hooks (`loom-run::hook`)

**Consumes:** Tasks B1, B5, B6. **Produces:** `pub fn handle(event: Event, env: &HookEnv, stdin: &str) -> HookOutput`
with `pub enum Event { SessionStart, PreToolUse, Stop }`, `pub struct HookEnv { pub role: Option<Role>, pub brief: Option<PathBuf>, pub plugin_root: Option<PathBuf>, pub work: PathBuf }`
(work = the hook input's `cwd`, else the process's), `pub struct HookOutput { pub stdout: String }`.
A new event is one module plus one match arm.

- **session_start:** role set → `{"hookSpecificOutput":{"hookEventName":"SessionStart","additionalContext": <text>}}`
  with `overlay/common.md` + `overlay/<role>.md` + brief summary (key, design/plan paths or output
  dir, criterion ids) + `Loom workflow kit <version>` (manifest of `plugin_root`); text over
  10,000 characters → the overlay is cut and a line says so (never silently).
- **pre_tool_use:** role set; deny JSON (`hookSpecificOutput.permissionDecision = "deny"`,
  `permissionDecisionReason`) for: the three disallowed tools (reason names `DECIDER_TOOL`); a
  `Skill` call whose `skill` input names a removed skill, with or without the `loom-kit:` prefix
  (reason: the R-c pointer); in role implementer, an `Agent`/`Task` call classified
  `FinalReviewer` (reason of R-u). Every `Agent`/`Task` call in role implementer is appended to
  the dispatch log with `allowed`. Anything else → empty stdout (no decision).
- **stop:** role set; run `check::run`; failures and fewer than 3 blocks recorded in
  `.git/loom/stop-blocks` → `{"decision":"block","reason": <failures, one per line>}` and the
  counter +1; else empty stdout. Slicer: run `keys::assign(output_dir)` before the check.
- Malformed stdin or missing brief in worker mode → deny (pre-tool-use) or block (stop, counting
  toward 3) with the error as reason; session-start prints the error as context. No role → empty
  stdout for every event.

- [ ] **Step 1: tests** (`crates/loom-run/tests/kit_hooks.rs`, hook input fixtures in
  `tests/fixtures/hooks/*.json` shaped like the hooks documentation's examples): for each role,
  `AskUserQuestion`, `EnterPlanMode`, `ExitPlanMode` → deny with `mcp__loom__ask_decider` in the
  reason (`// AC: TU-04.4`); no role → empty for all three events (`// AC: TU-04.4`); `Skill`
  with `loom-kit:bmad-build` and `bmad-code-review` → deny with the pointer (`// AC: TU-04.3`);
  implementer `Agent` with a final-review prompt → deny and logged `allowed: false`, with a
  task-reviewer prompt → empty and logged `allowed: true` (`// AC: TU-04.6`); session-start for
  refiner contains both overlay texts, the criterion ids and `Loom workflow kit 1.0.0` and is
  under 10,000 characters (`// AC: TU-04.4`, `// AC: TU-04.5`); stop for refiner with a failing
  work tree → block listing the gap, 3 times, then empty (`// AC: TU-04.6`); malformed JSON →
  deny/block. Use a fixture kit dir (`tests/fixtures/kit-min/`) with a manifest, overlay files and
  the four templates.
- [ ] **Step 2–5:** FAIL, implement, PASS, commit `feat(run): the kit's hooks (P04)`.

### Task B8: Kit version check, per-run env and mounts (TU-04.5)

**Files:** `crates/loom-run/src/{kit,config}.rs`, `runner/run.rs`, `launcher/{mod,podman,local}.rs`,
`crates/loom-core/src/run/event.rs`.
**Produces:** `Kit::manifest_version(&self) -> &str`; `KitError::{NoManifest, VersionMismatch { tag, manifest }}`;
`RunEvent::Kit { repository, version, kit_version }`; `RunSpec.env: BTreeMap<String, String>`
(`#[serde(default)]`; names must pass `is_env_name`, values never secret), `RunSpec.mounts: Vec<Mount>`,
`pub struct Mount { pub host: PathBuf, pub container: String }` (always read-only); both carried
in `LaunchContext` and passed by the Podman launcher as `--env NAME=value` and `-v host:container:ro,z`,
and by the local launcher as environment (mounts ignored there, documented).

- [ ] **Step 1: tests:** unit in `kit.rs`: a checkout whose `.claude-plugin/plugin.json` says
  `1.0.0` prepared as `kit-v1.0.0` → OK and `manifest_version() == "1.0.0"`; as `kit-v1.0.1` →
  `VersionMismatch`; as a branch ref (`loom-kit-1.0.0`) → OK; no manifest → `NoManifest`
  (all `// AC: TU-04.5`; build the checkout from a local temp git repo with tags). Runner test in
  `tests/local_runs.rs`: the `Kit` event carries `kit_version` (`// AC: TU-04.5`). Podman args
  unit test: `env` and `mounts` appear as `--env LOOM_ROLE=refiner` and `-v <host>:/loom/brief.json:ro,z`;
  an invalid env name is refused.
- [ ] **Step 2–5:** FAIL, implement, PASS (Windows: everything but the Podman args test, which is
  plain arg building and runs everywhere), commit `feat(run): check the kit's version; per-run env and mounts (P04)`.

### Task B9: Provisioning BMad's runtime (`loom-run::provision`, R-t)

**Produces:** `pub fn provision(copy: &Path, kit: &Path) -> Result<Vec<PathBuf>, ProvisionError>`.

- [ ] **Step 1:** read `skills/core-tools/bmad/scripts/setup.py` and `bmod.toml` (`scripts = …`)
  in the fork and write down, in the module doc, the exact source → destination list that setup
  copies (expected: `skills/core-tools/bmad/scripts/*.py` → `_bmad/scripts/`,
  `skills/method/bmod-method/scripts/tickets.py` → `_bmad/method/scripts/`, and any others setup
  copies). Config files under `_bmad/` are never touched.
- [ ] **Step 2: tests** (`// AC: TU-04.2`): on a temp copy with `_bmad/config.toml`, provisioning
  from the fixture kit writes exactly the listed files, byte-equal to the kit's, leaves the config
  byte-equal, and is idempotent; a missing source → `ProvisionError::Missing(path)`.
- [ ] **Step 3–5:** implement (`std::fs`), PASS, commit `feat(run): provision BMad's runtime from the kit (P04)`.

### Task B10: The `loom kit` commands

**Files:** `crates/loom/src/{cli,main,kit_cmd}.rs`, `crates/loom/Cargo.toml`, `crates/loom/tests/kit_cmd.rs`.

Subcommands (spec §5.4): `loom kit hook <session-start|pre-tool-use|stop>` (stdin → stdout, env
`LOOM_ROLE`, `LOOM_BRIEF`, `CLAUDE_PLUGIN_ROOT`; always exit 0, the decision is in the JSON);
`loom kit check --role <r> --brief <file> --work <dir>` (prints failures and notes; exit 0 pass,
1 failures, 2 unreadable); `loom kit keys <dir>` (prints assignments; exit 0, 2 on error);
`loom kit provision <dir> --kit <kit>`; `loom kit schemas <dir>` (writes `loom-core::kit::schemas()`).

- [ ] **Step 1: tests:** clap parse tests in `cli.rs`; `kit_cmd.rs` runs the built binary
  (`env!("CARGO_BIN_EXE_loom")`) for `hook pre-tool-use` with `LOOM_ROLE=refiner` and an
  `AskUserQuestion` input → deny JSON (`// AC: TU-04.4`), and `check --role refiner` on a passing
  and a failing fixture → exit 0 / 1 (`// AC: TU-04.6`).
- [ ] **Step 2–5:** FAIL, implement, PASS, commit `feat(cli): the loom kit commands (P04)`.

### Task B11: Tests against the pinned kit

**Files:** `crates/loom-run/tests/fixtures/kit.toml` (`repository = "https://github.com/FPGSchiba/bmad-method"`,
`version = "loom-kit-1.0.0"`, the fork PR's branch, until Task B14), `crates/loom-run/tests/kit_pinned.rs`,
`crates/loom-plan/tests/fixtures/kit-sandbox/`, a shared helper `tests/support/pinned_kit.rs`
(prepares the kit once per test binary through `Kit::prepare` into a temp `data_dir`, and a full
clone for TU-04.1).

- [ ] **Step 1: tests** (each `// AC:` as named):
  - `TU-04.1`: `kit.toml` `upstream.bmad` is a semver tag without pre-release; `git merge-base
    --is-ancestor <tag> HEAD` in the full clone; parse the README's "Changes from upstream" lines
    (`` - `<glob>`: … ``, `globset`), compare with `git diff --name-only <tag>..HEAD`: every path
    matched, every line used.
  - `TU-04.2`: (1) every front-matter key of `ticket-template.md`, `bug-template.md`,
    `spike-template.md` (their YAML blocks, commented Loom lines uncommented by the test) is a
    property of `loom_plan::schema` for `leaf` (and `epic` for the container keys), and
    `key`, `loom`, `needs`, `origin` are among them; every entry key of `tickets-template.toml` is
    a property of `tickets-toml`. (2) the sandbox: copy `kit-sandbox/` to temp, `provision`,
    run `uv run _bmad/method/scripts/tickets.py add …` twice and `pull` for each (exact arguments
    from `tickets.py --help` of the pinned kit; written into the test), append two numbered
    Given/When/Then criteria under each story's Requirements, `keys::assign`, then
    `loom_plan::check` → no error. Skip nothing: if `uv` is missing the test fails with "uv is
    required (gate/tools.toml)".
  - `TU-04.3`: the six folders are absent under `skills/method/`; `plugin.json` skills paths do
    not reach them; `retired.toml` `removed` holds the six; `roster.toml` has no `bmad-agent-dev`;
    `bmod.toml` `skills` holds none of them and no `update_source`/`source` in `bmod.toml` or
    `modules.toml` contains `bmad-code-org`; the R-c pointer sentence occurs in the `bmad` agent's
    files and no removed skill's name occurs outside `retired.toml` and `README.md`.
  - `TU-04.4`: the shims: run `bash hooks/run-hook.cmd <event>` with an empty env (no
    `LOOM_ROLE`) → exit 0, no output, for all three events; with `LOOM_ROLE=refiner` and a `PATH`
    without `loom` → the deny JSON / block JSON / text of Task A5 Step 2 (Linux and Windows-with-bash
    only: `#[cfg_attr(not(unix), ignore = "needs bash; runs in CI on Linux")]`); `hooks.json`
    matchers cover the three tools, `Skill` and `Agent`; each overlay file is under 8,000
    characters; `common.md` contains `mcp__loom__ask_decider`, `kind: question` and `kind: approval`.
  - `TU-04.5`: `plugin.json` `version` is semver; `Kit::prepare` of the pin succeeds and its
    `manifest_version()` equals it; once the pin is a `kit-v*` tag the tag's version equals it.
  - `TU-04.6`: `markers_match_the_pinned_kit` (Task B5) and `implementer.md` contains the two
    sentences of Task A5 Step 1.
- [ ] **Step 2:** run `cargo nextest run -p loom-run kit_pinned` → PASS against the fork branch.
- [ ] **Step 3:** commit `test(run): prove the TU-04 criteria against the pinned kit (P04)`.

### Task B12: The live test and its stub decider (D1, R-s)

**Files:** `crates/loom-run/tests/kit_live.rs`, `crates/loom-run/tests/support/stub_decider.rs`,
`crates/loom-run/tests/fixtures/live/` (sandbox repos, Containerfile), root `Cargo.toml`
(`rmcp` in `[workspace.dependencies]`), `crates/loom-run/Cargo.toml` (dev-dependency).

- [ ] **Step 1:** the stub: a stdio MCP server built with `rmcp` (server + stdio transport
  features), one tool `ask_decider` whose input schema is `loom_core::kit::AskDecider`'s and which
  replies `DeciderReply { outcome: Answered | Approved, answer: "Decide by the directives and record your assumption in the design.", decided_by: StandIn }`,
  appending each call to a JSON-lines file. Built as a test binary target (`[[test]]` with
  `harness = false`, or a `[[bin]]` behind `required-features = ["live-test"]`; the builder picks,
  and documents it in the README).
- [ ] **Step 2:** `kit_live.rs` (Linux only, `#[ignore = "needs a Claude login, Podman and network; spends usage; run by hand (decision 0027)"]`):
  the refiner and implementer cases of spec §5.8, through P03's `Runner` with
  `RunSpec { env: {LOOM_ROLE, LOOM_BRIEF}, mounts: [brief, stub binary, loom binary], extra_args: ["--disallowedTools", <the three>, "--mcp-config", <json for server loom>] }`.
  Assertions exactly as spec §5.8; it prints the dispatch log and the stub's call log.
- [ ] **Step 3:** run `cargo nextest run -p loom-run kit_live` → the test is listed as ignored and
  does not run; `cargo build --tests` passes. Do **not** run it (D1: Jann runs it after the review).
- [ ] **Step 4:** commit `test(run): the live kit test, run by hand (P04)`.

### Task B13: READMEs and the gate

- [ ] **Step 1:** READMEs: `loom-core` (the kit contract), `loom-plan` (paths, brief, keys, the
  new rule), `loom-run` (hooks, checks, dispatch log, provisioning, version check, `env`/`mounts`,
  the image contract additions: `loom`, `uv`, `gh` in the worker image for P05; how to run the
  live test), `loom` (the `kit` commands).
- [ ] **Step 2:** `cargo xtask gate` on Windows; read every part's verdict. Expected: all pass
  except `test` parts that need `uv` before Task B0 is merged (state it in the PR).
- [ ] **Step 3:** commit `docs: the workflow kit in the crate READMEs (P04)`.

### Task B14: Tag, pin, PR

- [ ] **Step 1:** wait for Jann's merge of the fork PR (Task A6). Then
  `git tag -a kit-v1.0.0 -m "Loom workflow kit 1.0.0" <merge commit>` and push it (R-q); the PR branch is deleted with the merge.
- [ ] **Step 2:** `tests/fixtures/kit.toml` `version = "kit-v1.0.0"`; run `kit_pinned` → PASS
  (now also the tag check of TU-04.5). Commit `test(run): pin the kit at kit-v1.0.0 (P04)`.
- [ ] **Step 3:** merge `origin/main` (Task B0 merged), run `cargo xtask gate`, read it; push;
  open the PR `feat(run): the workflow kit (P04)` with the filled template, every `Ruling:` of the
  spec (R-a to R-u) listed, the fork PR and the companion PR linked, and "The live test runs after
  the review (decision 0027)." Do not enable auto-merge in this step (the review step decides).

If Jann hasn't merged the fork PR or the companion PR when Tasks B0–B13 are done, open the PR in
Step 3 anyway, pinned to `loom-kit-1.0.0` and marked "pin switches to `kit-v1.0.0` after the fork
PR merges", and note it in the trial record. Never pin to an unmerged tag.
