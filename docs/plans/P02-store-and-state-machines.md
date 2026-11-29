# P02 · Store and state machines — implementation plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development to
> implement this plan task-by-task, in a fresh session (`CLAUDE.md`). Steps use checkbox
> (`- [ ]`) syntax for tracking.

**Goal:** Epics and stories move through typed state machines; every move is an event in
PostgreSQL that the current state can be rebuilt from; `_state/` in the planning repo follows the
database, committed at most once a minute without touching Jann's files; a Loom killed at any
point and restarted ends where an unkilled one does.

**Architecture:** The rules are pure functions in `loom-core::state`. `loom-store::state` applies
a move in one transaction (idempotency check, row lock, rule, event insert, current-state upsert,
`pg_notify`). `loom-plan::mirror` renders the `_state/` files from a snapshot and the planning
repo. `loom::state_sync` (the `loom` crate gains a library) listens for notifications and
flushes: fetch, reset, render, stage only `_state/`, commit, push, retry on rejection. Crash
points (`fail` crate, tests only) mark every lasting step; the crash test aborts a child process
at each one.

**Tech Stack:** Rust 1.99.1 (edition 2024); `sqlx` 0.8 (PostgreSQL, runtime queries, `PgListener`;
adds the `json` and `time` features), `time` (timestamps; plan change below), `serde`/`serde_json`, `toml`,
`tokio`, `tokio-util` (`CancellationToken`), `fail` 0.5 (feature `failpoints`, tests only),
`thiserror`, `tracing`; the `git` CLI through `loom_run::git` (T5); dev: `tempfile`.

**Spec:** `docs/specs/phases/P02-store-and-state-machines.md` (approved by Jann, 29 Nov 2026).
Read it whole before Task 1; its §5 is the design and its rulings R-a to R-s bind every task.
Decisions 0027–0030. P01's spec R-p fixes the `_state/` file layout.

**Plan change (Jann, 29 Nov 2026, implementation session):** `cargo deny` refuses `chrono`
(RUSTSEC-2026-0543, unmaintained). Timestamps use the `time` crate and sqlx's `time` feature
instead (`StoredEvent.at: time::OffsetDateTime`). Decision 0031.

**Before Task 1:**
1. P03 (PR #15) has merged, and the P02 phase spec has reached `main` through its own spec PR
   (`docs/` is protected). Merge `origin/main` into this branch, so P03's `loom-store`, `TestDb`
   and `loom-run` are here and `ac-trace` finds the phase's ACs. If P03 hasn't merged, stop and
   ask Jann.
2. Have a throwaway PostgreSQL for the tests: `LOOM_TEST_DATABASE_URL` set, either by hand
   (`crates/loom-store/README.md`) or, once Task 1's branch exists, with its `cargo xtask db up`.

---

## Files and areas P02 touches

Task 1 is a separate gate PR (protected paths only). Everything else is the phase PR and touches
no protected path; the root `Cargo.toml` is protected only in `[workspace.lints]`, which P02
doesn't touch. **If `cargo deny` refuses a new dependency, stop and ask Jann** (`deny.toml` is
protected).

| Area | Paths | Tasks | PR |
|---|---|---|---|
| Gate: database helper | `xtask/src/db.rs`, `xtask/src/main.rs` (subcommand), `xtask/src/checks/cargo_cmds.rs`, `xtask/src/checks/coverage/**`, `xtask/tests/db.rs`, `gate/tools.toml`, `docs/gate.md` | 1 | gate PR, waits for Jann |
| Workspace | `Cargo.toml` (`[workspace.dependencies]` only), `Cargo.lock` | 2, 3, 7, 9 | phase |
| State rules | `crates/loom-core/{Cargo.toml,README.md,src/state.rs}`, `crates/loom-core/src/state/**` | 2 | phase |
| Store | `crates/loom-store/{Cargo.toml,README.md}`, `crates/loom-store/migrations/0002_state.sql`, `crates/loom-store/src/{lib.rs,error.rs}`, `crates/loom-store/src/state/**`, `crates/loom-store/tests/state.rs` | 3, 4, 9 | phase |
| Mirror rendering | `crates/loom-plan/{README.md,src/lib.rs,src/model/state_mirror.rs}`, `crates/loom-plan/src/mirror.rs`, `crates/loom-plan/tests/mirror.rs` | 5 | phase |
| Git runner | `crates/loom-run/src/{lib.rs,git.rs}` (visibility and docs only) | 6 | phase |
| Mirror sync | `crates/loom/{Cargo.toml,README.md}`, `crates/loom/src/lib.rs`, `crates/loom/src/state_sync/**`, `crates/loom/tests/{state_sync.rs,crash.rs}`, `crates/loom/tests/crash/**`, `crates/loom/tests/fixtures/planning/**` | 6, 7, 8, 9, 10 | phase |
| Trial | `docs/trial/P02-store-and-state-machines.md` | 11 | phase |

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

## Acceptance criteria (umbrella §9 P02, verbatim)

**TU-02 State**
- TU-02.1 The epic and story state machines of §3.2 are encoded as types. An illegal transition
  is unrepresentable or a typed error, tested for every pair of states.
- TU-02.2 Every transition is an event in PostgreSQL with its time, cause and actor (Loom, decider
  or Jann). Current state can be rebuilt from the events.
- TU-02.3 `_state/` mirror files are written on each transition and committed to the planning
  repo, batched at most once a minute. A conflict with Jann's commits never touches his files.
- TU-02.4 After a kill at any point, a restarted Loom reaches the same state as one that wasn't
  killed (crash test over a scripted run).

## Review Focus

Inputs the spec implies but no AC names; each has its test in the owning task.

1. **A kill in the middle of a git command** leaves `.git/index.lock` in the sync's clone. The
   restarted sync removes a stale lock (it owns the clone, R-o) and flushes normally. Test in
   Task 8.
2. **The remote is unreachable** (network down, wrong URL) during a flush: the flush returns
   `SyncError::Git`, is logged, and the next notification or the next start flushes again; no
   tight retry loop, no panic. Test in Task 7.
3. **Clock skew**: the last `_state/` commit carries a time in the future. The sync waits at most
   one interval, never longer. Test in Task 8.
4. **A row with a state name this Loom doesn't know** (hand-edited, or written by a newer Loom):
   reading it gives `StoreError::Corrupt` naming the item and the text, never a panic; `verify()`
   reports it. Test in Task 4.
5. **A `_state/` file edited by hand** on the remote (or one that names no item): the next flush
   overwrites or deletes it, and the result passes `loom plan check`. Test in Task 7.

---

## Shared vocabulary (the types tasks hand to each other)

`loom-core::state` (Task 2; P01's `EpicState`, `StoryState` stay as they are and gain
`fn name(self) -> &'static str`, the kebab-case name):

```rust
pub enum ItemKind { Epic, Story }                       // serde kebab-case
pub struct ItemRef { pub project: String, pub kind: ItemKind, pub key: String,
                     pub component: String, pub epic: Option<String> } // epic: stories only
pub enum Actor { Loom, Decider, Jann }                   // serde kebab-case
#[non_exhaustive] #[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Cause {
    EpicSeen { commit: Option<String> }, EpicChanged { commit: Option<String> },
    IntakeAccepted, SlicingMerged { pr: u64 },
    RunStarted { run: RunId }, RunSucceeded { run: RunId }, RunFailed { run: RunId, note: String },
    PrOpened { pr: u64 }, PrMerged { pr: u64, commit: Option<String> },
    Blocked { run: Option<RunId>, note: String }, Unblocked { decision: Option<String>, note: String },
    Restarted { note: String }, StoriesMerged, Scripted { note: String },
}
pub enum EpicWork { Intake, Slicing, Active }
pub enum EpicStatus { Intake, Slicing, Active, Blocked { from: EpicWork }, Done }
pub enum StoryWork { Queued, Refining, Refined, Implementing, InReview }
pub enum StoryStatus { Queued, Refining, Refined, Implementing, InReview,
                       Blocked { from: StoryWork }, Merged }
pub enum ItemStatus { Epic(EpicStatus), Story(StoryStatus) }
pub struct ItemSnapshot { pub item: ItemRef, pub status: ItemStatus }
#[derive(thiserror::Error)] #[error("{kind} can't move from {from} to {to}")]  // from: "not seen" when None
pub struct IllegalTransition { pub kind: ItemKind, pub from: Option<&'static str>, pub to: &'static str }
```

`RunId` is P03's `loom_core::run::RunId`. Every type derives `Debug, Clone, PartialEq, Eq,
Serialize, Deserialize` (the statuses also `Copy`).

`loom-store::state` (Tasks 3–4):

```rust
pub struct MoveRequest { pub item: ItemRef, pub to: Target, pub actor: Actor,
                         pub cause: Cause, pub idempotency_key: String }
pub enum Target { Epic(EpicState), Story(StoryState) }
pub struct StoredEvent { pub id: i64, pub item: ItemRef, pub seq: i32,
                         pub from: Option<ItemStatus>, pub to: ItemStatus, pub actor: Actor,
                         pub cause: Cause, pub idempotency_key: String,
                         pub at: time::OffsetDateTime }
pub struct StateStore { /* PgPool */ }
pub struct StateListener { /* PgListener */ }
```

`StoreError` gains: `Illegal(#[from] IllegalTransition)`, `KindMismatch { key }`,
`IdempotencyMismatch { key }`, `Conflict { key }`, `UnknownEpic { project, component, epic }`,
`Corrupt { item, detail }`, `Diverged { item, detail }`.

---

### Task 1: The `cargo xtask db` gate PR (decision 0028, spec §5.8)

Its own worktree and branch: `git worktree add .worktrees/gate-xtask-db -b gate/xtask-db
origin/main`. Every path here is protected, so this PR waits for Jann (hard rule 2). Open it, then
go on with Task 2 in the phase worktree without waiting (R-s).

**Files:**
- Create: `xtask/src/db.rs`, `xtask/tests/db.rs`
- Modify: `xtask/src/main.rs` (the `db up|down` subcommand), `xtask/src/checks/cargo_cmds.rs`
  (`test`), `xtask/src/checks/coverage/` (where it runs `cargo llvm-cov`), `gate/tools.toml`
  (`[images] postgres = "docker.io/library/postgres:18@sha256:<digest>"`; look the digest up with
  `docker buildx imagetools inspect postgres:18`), the parser of `gate/tools.toml` (accepts the
  `[images]` table), `docs/gate.md` §1 (the `test` and `coverage` rows and a paragraph on the
  helper)

**Interfaces:**
- Produces: `db::Runtime { Docker, Podman }` with `fn detect() -> Result<Runtime, DbError>`
  (Docker first, then Podman, by `which`); `db::Ephemeral` (a started container, removed in
  `Drop`, `fn url(&self) -> &str`); `fn up(runtime) -> Result<Ephemeral, DbError>`;
  `fn down(runtime) -> Result<usize, DbError>` (removes every container with the label
  `loom.xtask=db`, returns the count); `fn database_url() -> Result<(String, Option<Ephemeral>), DbError>`:
  the set variable and `None`, or a started container's URL and the guard.

- [ ] **Step 1: Write the failing tests.** Unit (in `db.rs`):
  `detect_prefers_docker_then_podman` (a fake `PATH` with both → Docker; only `podman` → Podman;
  neither → `DbError::NoRuntime` whose message names both and `LOOM_TEST_DATABASE_URL`);
  `run_args_bind_loopback_only` (the `run` arguments contain `-p 127.0.0.1::5432`,
  `--label loom.xtask=db`, `-e POSTGRES_HOST_AUTH_METHOD=trust`, `--rm`, and the pinned image
  from `gate/tools.toml`); `url_from_port_output` (`"127.0.0.1:49153\n"` →
  `postgres://postgres@127.0.0.1:49153/postgres`; `"0.0.0.0:49153\n[::]:49153\n"` takes the first
  line). Behaviour (`xtask/tests/db.rs`, needs Docker or Podman, as CI has):
  `up_then_down` (`cargo xtask db up` prints a `LOOM_TEST_DATABASE_URL=` line whose port accepts a
  TCP connection; `cargo xtask db down` removes it: the label lists nothing after).
- [ ] **Step 2:** `cargo test -p xtask db` → FAIL.
- [ ] **Step 3: Implement.** `up` runs `<runtime> run -d …`, reads the port with
  `<runtime> port <id> 5432/tcp`, waits for `<runtime> exec <id> pg_isready -U postgres` (every
  250 ms, at most 30 s, else `DbError::NotReady` and the container is removed). The `test` and
  `coverage` parts call `database_url()` and pass the URL to their child commands with
  `Command::env` (never `std::env::set_var`); the guard lives until the part ends, also on
  failure. The `tools` part checks for a runtime only when the variable is unset and `test` or
  `coverage` is selected.
- [ ] **Step 4:** `cargo test -p xtask` → PASS. Then, without the variable set,
  `cargo xtask gate --only test` → the table shows `test` run against a started container, and
  `docker ps --filter label=loom.xtask=db` (or `podman ps …`) lists nothing afterwards.
- [ ] **Step 5:** Commit `feat(gate): start a throwaway PostgreSQL for the local gate`
  (no `Phase:` footer: it is a gate change). Run `cargo xtask gate` in the gate worktree; every
  part passes. Push, open the PR `feat(gate): start a throwaway PostgreSQL for the local gate
  (gate)` with the template filled and the protected paths listed. Never enable auto-merge, never
  ask for a merge (hard rule 2); tell Jann it waits for him.

### Task 2: The state machines

**Files:**
- Modify: `crates/loom-core/src/state.rs` (becomes the module root: keeps P01's enums and their
  test, declares the submodules), `crates/loom-core/Cargo.toml` (`thiserror`), `Cargo.toml`
  (workspace deps for later tasks: `time = "0.3"` (with the features the store needs), `fail = "0.5"`,
  sqlx features `json` and `time`)
- Create: `crates/loom-core/src/state/{item.rs,cause.rs,epic.rs,story.rs,illegal.rs}`

**Interfaces:**
- Produces: the shared vocabulary of `loom-core::state`, and
  `EpicStatus::next(current: Option<EpicStatus>, to: EpicState) -> Result<EpicStatus, IllegalTransition>`,
  `EpicStatus::state(self) -> EpicState`, `EpicStatus::blocked_from(self) -> Option<EpicState>`,
  `EpicStatus::from_parts(state: EpicState, blocked_from: Option<EpicState>) -> Option<EpicStatus>`
  (None for a combination the type can't hold); the same four for `StoryStatus`;
  `ItemStatus::{kind, name, blocked_from_name}` (the plain names for the database).

- [ ] **Step 1: Write the failing tests** (unit, next to the rules):
  - `epic_every_pair` and `story_every_pair`: an expected table written out literally in the test,
    straight from spec §5.2 (from "not seen", from every plain state, and from `Blocked { from }`
    for every work state), against every target plain state. Each allowed pair gives the expected
    status (a move to `blocked` gives `Blocked { from: <current> }`; out of `blocked` to its own
    `from` gives that state); each other pair gives `IllegalTransition` with `from` and `to`
    names. Count check: the test asserts it covered (1 + 4 + 3) × 5 epic and (1 + 6 + 5) × 7 story
    cases.
  - `illegal_message`: `story can't move from refined to merged`; `epic can't move from not seen
    to done`.
  - `from_parts_rejects_impossible`: `(Blocked, None)`, `(Blocked, Some(Blocked))`,
    `(Blocked, Some(Merged))`, `(Queued, Some(Queued))` → `None`; every valid pair round-trips
    through `state()` and `blocked_from()`.
  - `cause_json`: `Cause::RunFailed { run, note }` serializes as
    `{"kind":"run-failed","run":"<uuid>","note":"…"}` and back; `Actor::Decider` as `"decider"`.
  - A `compile_fail` doc test on `StoryStatus`: `StoryStatus::Blocked { from: StoryWork::Merged }`
    does not compile (TU-02.1, "unrepresentable").
- [ ] **Step 2:** `cargo test -p loom-core` → FAIL.
- [ ] **Step 3: Implement** the rules as one `match` per machine over `(current, to)`, each arm a
  row of the spec's table; no table built at run time. `IllegalTransition`'s `kind` displays as
  `epic`/`story`.
- [ ] **Step 4:** `cargo test -p loom-core` and `cargo test --doc -p loom-core` → PASS.
- [ ] **Step 5: Commit** `feat(core): the epic and story state machines`. Tests carry
  `// AC: TU-02.1`.

### Task 3: Applying a move in PostgreSQL

**Files:**
- Create: `crates/loom-store/migrations/0002_state.sql` (spec §5.4, plus
  `create index on state_events (project, kind, key, seq)` only if the unique constraint doesn't
  already serve it; it does, so none), `crates/loom-store/src/state/{mod.rs,apply.rs,rows.rs}`,
  `crates/loom-store/tests/state.rs`
- Modify: `crates/loom-store/src/{lib.rs,error.rs}`, `crates/loom-store/Cargo.toml` (`serde_json`
  and `time` to dependencies)

**Interfaces:**
- Consumes: Task 2's types; P03's `TestDb`.
- Produces: `StateStore::new(pool: PgPool) -> StateStore`;
  `StateStore::apply(&self, request: &MoveRequest) -> Result<StoredEvent, StoreError>`;
  `StateStore::current(&self, project: &str, kind: ItemKind, key: &str) -> Result<Option<ItemSnapshot>, StoreError>`;
  `StateStore::events(&self, project: &str, kind: ItemKind, key: &str) -> Result<Vec<StoredEvent>, StoreError>`.
  `rows.rs` holds the one mapping between rows and types (state names via Task 2's `name()` and
  `from_parts`; an unknown name is `StoreError::Corrupt`).

- [ ] **Step 1: Write the failing tests** (`tests/state.rs`, each on its own `TestDb`):
  - `first_move_then_flow`: epic `ED-1` → `intake` → `active`; story `ED-2` (epic `ED-1`) →
    `queued` → `refining`; `events` of `ED-2` has seq 1 and 2, `from` `None` then `Queued`, the
    request's actor and cause, and an `at` within a minute of now.
  - `every_actor_and_cause_round_trips`: three moves by `Loom`, `Decider`, `Jann` with three
    different causes read back equal.
  - `illegal_move_is_refused_and_stores_nothing`: `queued` → `merged` gives
    `StoreError::Illegal`; `events` is unchanged.
  - `blocked_remembers_and_returns`: `implementing` → `blocked` → `implementing` works;
    `blocked` → `refined` is `Illegal`; `current` shows `Blocked { from: Implementing }` between.
  - `kind_mismatch`: an `ItemRef` of kind `Story` with `Target::Epic(..)` → `KindMismatch`.
  - `same_key_same_move_returns_the_stored_event` (same id, one row) and
    `same_key_other_move_is_a_mismatch` (`IdempotencyMismatch`, nothing stored).
  - `racing_first_events_one_wins`: two `apply` calls for a new item with different keys, run
    concurrently on two connections (`tokio::join!`): exactly one succeeds, the other is `Conflict`
    or (if it ran second) `Illegal` from `queued` to `queued`; one row exists.
  - `story_needs_its_epic`: a story's first move with epic `ED-9` unseen → `UnknownEpic`; with its
    epic seen in another component → `UnknownEpic`; a backlog story (epic `None`) needs nothing.
  - `notify_on_commit_only`: a `PgListener` on `loom_state` receives the project after a
    successful `apply` and nothing after a refused one (wait 200 ms).
- [ ] **Step 2:** `cargo test -p loom-store --test state` → FAIL.
- [ ] **Step 3: Implement** `apply` exactly as spec §5.4 steps 1–4, in one `sqlx` transaction;
  the unique-violation of the first insert (SQLSTATE `23505` on the `seq` constraint) becomes
  `Conflict`. Log each applied move with `tracing::info!` (item, from, to, actor).
- [ ] **Step 4:** `cargo test -p loom-store` → PASS.
- [ ] **Step 5: Commit** `feat(store): apply epic and story moves as events`. Tests carry
  `// AC: TU-02.2` (and `TU-02.1` on the illegal-move and blocked tests).

### Task 4: Snapshot, rebuild, verify, listen

**Files:**
- Create: `crates/loom-store/src/state/{read.rs,verify.rs,listen.rs}`
- Modify: `crates/loom-store/src/state/mod.rs`, `crates/loom-store/tests/state.rs`

**Interfaces:**
- Produces: `StateStore::snapshot(&self, project: &str) -> Result<Vec<ItemSnapshot>, StoreError>`
  (ordered by kind, then key); `StateStore::rebuild(&self, project, kind, key) -> Result<Option<ItemStatus>, StoreError>`
  (folds the events through Task 2's `next`); `StateStore::verify(&self) -> Result<(), StoreError>`
  (every item of every project; the first difference is `Diverged`, an unreadable row
  `Corrupt`); `StateStore::listener(&self) -> Result<StateListener, StoreError>` and
  `StateListener::recv(&mut self) -> Result<Option<String>, StoreError>` (the project, or `None`
  when the connection was lost and re-established, so the caller flushes once, R-n).

- [ ] **Step 1: Write the failing tests:**
  - `rebuild_equals_current_after_a_mixed_run`: one epic and three stories through 15 moves
    (with a block, an unblock, a restart to `queued`, a re-intake); `rebuild` of each equals
    `current`; `verify()` is `Ok`.
  - `verify_finds_a_tampered_row`: `update current_state set state = 'refined'` on one story →
    `Diverged` naming it.
  - `corrupt_state_name` (Review Focus 4): `update current_state set state = 'archived'` →
    `current` and `verify` give `Corrupt` with the item and `archived`.
  - `snapshot_is_per_project`: moves in projects `a` and `b`; `snapshot("a")` holds only `a`'s.
  - `listener_reports_reconnect`: after `pg_terminate_backend` of the listener's connection,
    `recv` returns `Ok(None)`, then the next `apply` arrives as `Some("a")`.
- [ ] **Step 2:** `cargo test -p loom-store --test state` → FAIL.
- [ ] **Step 3: Implement.** `listen.rs` wraps `sqlx::postgres::PgListener::try_recv`.
- [ ] **Step 4:** `cargo test -p loom-store` → PASS.
- [ ] **Step 5: Commit** `feat(store): rebuild and verify state from its events`. Tests carry
  `// AC: TU-02.2`.

### Task 5: Rendering the mirror files

**Files:**
- Create: `crates/loom-plan/src/mirror.rs`, `crates/loom-plan/tests/mirror.rs`
- Modify: `crates/loom-plan/src/model/state_mirror.rs` (derive `Serialize` too),
  `crates/loom-plan/src/lib.rs`

**Interfaces:**
- Consumes: `ItemSnapshot`, `PlanningRepo`.
- Produces: `loom_plan::mirror::render(items: &[ItemSnapshot], repo: &PlanningRepo) -> BTreeMap<String, String>`:
  repo-relative `/` paths to file text, only for items present in `repo` (R-p): an epic when the
  repo has an epic with its key in its component (any initiative depth); a story when the repo has
  a story with its key in its component under the epic with the stored epic key (or outside any
  epic when that is `None`), and, for a story in an epic, the epic is rendered too. Files per spec
  §5.5, text produced by `toml::to_string` of `StateMirror`.

- [ ] **Step 1: Write the failing tests** (`tests/mirror.rs`, against a new fixture
  `crates/loom-plan/tests/fixtures/mirror/`: a made-up planning repo, project `shop`, component
  `web`, epic `SH-1` with stories `SH-2` and `SH-3`, backlog story `SH-5`, passing `check`; tests
  that write files copy it to a `tempfile` dir first):
  - `renders_one_file_per_epic_and_a_backlog`: epic `blocked` from `active` with two stories and a
    backlog story → `_state/<c>/<epic key>.toml` with `format = 1`, `epic = "blocked"`, both
    stories; `_state/<c>/backlog.toml` without `epic`.
  - `round_trips_through_parse`: every rendered file parses with `StateMirror::parse` to the same
    states.
  - `deterministic`: rendering twice, and from a shuffled input, gives identical text.
  - `leaves_out_items_gone_from_the_repo`: an epic key and a story key unknown to the repo are not
    rendered; a story stored under epic `X` but found under epic `Y` is not rendered.
  - `rendered_repo_passes_check`: write the files into the tree, `read` and `check` it: no
    finding of rule `broken-reference` or any error.
- [ ] **Step 2:** `cargo test -p loom-plan --test mirror` → FAIL.
- [ ] **Step 3: Implement.** No new dependency.
- [ ] **Step 4:** `cargo test -p loom-plan` → PASS; the committed schemas are unchanged
  (`Serialize` doesn't change them; P01's schema test proves it).
- [ ] **Step 5: Commit** `feat(plan): render the state mirror files`. Tests carry
  `// AC: TU-02.3`.

### Task 6: The `loom` library and the public git runner

**Files:**
- Modify: `crates/loom-run/src/lib.rs` (`pub mod git`), `crates/loom-run/src/git.rs`
  (`run`, `run_str`, `run_network`, `GitError`, `FETCH_LIMIT` become `pub` with docs; no other
  change), `crates/loom/Cargo.toml` (`[lib]` beside the bin; deps `loom-core`, `loom-store`,
  `loom-run`, `tokio`, `tokio-util`, `tracing`, `thiserror`; dev `tempfile`)
- Create: `crates/loom/src/lib.rs` (`pub mod state_sync;`), `crates/loom/src/state_sync/mod.rs`
  (types only), `crates/loom/tests/fixtures/planning/**`

**Interfaces:**
- Produces: `SyncConfig { project: String, clone: PathBuf, remote: String, branch: String,
  interval: Duration }`; `SyncError { Git(#[from] GitError), Store(#[from] StoreError),
  Read(#[from] ReadError), Io(#[from] std::io::Error), OutsideState { paths: Vec<String> },
  PushRejected { attempts: u32 } }`; `FlushOutcome { Committed { commit: String, files: usize },
  Unchanged }`; the trait `Clock: Send + Sync { fn now(&self) -> SystemTime; fn sleep(&self, d:
  Duration) -> BoxFuture<'_, ()>; }` with `SystemClock` (Ruling: a clock seam instead of tokio's
  paused clock, because R-q reads commit times from git, which a paused tokio clock can't move;
  the sync writes the author date from the clock with `git commit --date`, and reads `%at` —
  cost: one trait); the fixture planning repo: a made-up shop app, project `shop`, component
  `web`, epic `SH-1` with stories `SH-2`, `SH-3`, `SH-4`, a backlog story `SH-5`, all
  `loom: ready`; it passes `loom plan check`.

- [ ] **Step 1:** Write `crates/loom/tests/state_sync.rs::fixture_passes_check` (reads and checks
  the fixture: no errors) → FAIL until the fixture exists.
- [ ] **Step 2:** Make the git items public, add the library and fixture.
- [ ] **Step 3:** `cargo test -p loom -p loom-run` → PASS (loom-run's tests unchanged).
- [ ] **Step 4: Commit** `refactor(run): make the git runner public for the state sync`, then
  `feat(loom): the state sync's types and the fixture planning repo`.

### Task 7: One flush

**Files:**
- Create: `crates/loom/src/state_sync/{flush.rs,git_ops.rs}`
- Modify: `crates/loom/src/state_sync/mod.rs`, `crates/loom/tests/state_sync.rs`

**Interfaces:**
- Consumes: Tasks 4–6.
- Produces: `StateSync::new(store: StateStore, config: SyncConfig, clock: Arc<dyn Clock>) -> StateSync`;
  `StateSync::flush(&self) -> Result<FlushOutcome, SyncError>`: spec §5.6 steps 2–6 including the
  interval wait of Task 8 (here a no-op stub `wait_interval` that Task 8 fills). Git calls:
  `fetch` through `run_network` with `FETCH_LIMIT`, `push` likewise; the rest through `run_str`.

Test helper (in the test file): a bare remote made from the fixture in a temp dir, a clone of it
for the sync, and a second clone "jann" that commits and pushes as Jann.

- [ ] **Step 1: Write the failing tests:**
  - `flush_commits_the_state`: two moves, `flush` → `Committed`; the remote's
    `_state/web/SH-1.toml` holds them; the commit's `--name-only` lists only `_state/` paths.
  - `nothing_changed_no_commit`: a second `flush` → `Unchanged`, the remote's head unchanged.
  - `jann_pushed_meanwhile`: the sync's clone gets a `pre-push` hook that, on its first run only
    (a marker file), pushes a commit from "jann" changing `components/web/directives/engineering.md`
    and exits 0, so Loom's first push is rejected as non-fast-forward. The flush retries, ends
    `Committed`, Jann's file is byte for byte his on the remote, and Loom's commit touches only
    `_state/`.
  - `rejected_five_times`: a `pre-receive` hook that always rejects → `PushRejected { attempts: 5 }`.
  - `outside_state_is_refused`: a file outside `_state/` staged in the clone before `git add`
    (simulate by a test-only path through `flush_with_extra_staged`) → `OutsideState`, nothing
    committed. If that seam costs more than a dozen lines, test the staged-paths check as a unit
    test of `git_ops::check_only_state(paths)` instead.
  - `deleted_epic_leaves_state` (R-p): "jann" deletes story `SH-4` from the repo; the next flush
    removes it from `_state/web/SH-1.toml`; `loom plan check` of the remote's tree has no error.
  - `hand_edited_state_is_overwritten` (Review Focus 5): "jann" edits `_state/web/SH-1.toml` and
    adds `_state/web/stray.toml`; the next flush restores the file and deletes the stray one.
  - `unreachable_remote` (Review Focus 2): the remote dir renamed → `flush` is `Err(SyncError::Git)`;
    renamed back → the next `flush` is `Committed`.
- [ ] **Step 2:** `cargo test -p loom --test state_sync` → FAIL.
- [ ] **Step 3: Implement** per spec §5.6; the commit message is
  `chore(state): mirror Loom's state` with a body line `<n> files changed`.
- [ ] **Step 4:** `cargo test -p loom` → PASS.
- [ ] **Step 5: Commit** `feat(loom): flush the state mirror to the planning repo`. Tests carry
  `// AC: TU-02.3`.

### Task 8: Batching, waking and starting

**Files:**
- Create: `crates/loom/src/state_sync/{run.rs,interval.rs}`
- Modify: `crates/loom/src/state_sync/{mod.rs,flush.rs}`, `crates/loom/tests/state_sync.rs`

**Interfaces:**
- Produces: `StateSync::run(self, shutdown: CancellationToken) -> Result<(), SyncError>`: removes a
  stale `<clone>/.git/index.lock` (R-o: the clone is its own), flushes once, then loops on
  `StateListener::recv` (a `None` flushes once; a project other than `config.project` is ignored);
  a flush error is logged with `tracing::warn!` and the loop goes on (the next notification
  retries; never a tight loop). `interval::remaining(last_state_commit: Option<SystemTime>, now:
  SystemTime, interval: Duration) -> Duration`: `interval - (now - last)`, clamped to
  `0..=interval` (a future `last` gives `interval`, Review Focus 3). `flush` waits
  `remaining(...)` with `clock.sleep` before staging (spec §5.6 step 2, R-q).

- [ ] **Step 1: Write the failing tests:**
  - Unit in `interval.rs`: `none_means_now`, `old_commit_means_now`, `recent_commit_waits_the_rest`
    (last 20 s ago, interval 60 s → 40 s), `future_commit_waits_one_interval`.
  - `many_moves_one_commit` (a manual `Clock` that advances `now` by each `sleep`): 10 moves
    applied while `run` is going, then wait until the remote has a new `_state` commit → exactly
    one commit holds all 10; then one more move → the second commit's author time is ≥ 60 s after
    the first.
  - `restart_waits_out_the_last_commit` (R-q): commit a `_state` change dated 30 s before the
    clock's `now`; start `run` → its first flush sleeps 30 s on the clock before committing.
  - `move_from_another_pool_wakes_the_sync` (R-n): `apply` through a second `PgPool` on the same
    database → the remote gets the change.
  - `stale_index_lock_is_removed` (Review Focus 1): create `<clone>/.git/index.lock`, start `run` →
    the start flush commits.
  - `shutdown_ends_run`: cancel the token → `run` returns `Ok(())` within 1 s.
- [ ] **Step 2:** `cargo test -p loom --test state_sync` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4:** `cargo test -p loom` → PASS.
- [ ] **Step 5: Commit** `feat(loom): batch mirror commits to one a minute`. Tests carry
  `// AC: TU-02.3`.

### Task 9: Crash points

**Files:**
- Modify: `crates/loom-store/Cargo.toml` (`[features] failpoints = ["dep:fail", "fail/failpoints"]`,
  `fail` optional), `crates/loom-store/src/state/apply.rs`, `crates/loom/Cargo.toml`
  (`failpoints = ["dep:fail", "fail/failpoints", "loom-store/failpoints"]`; dev-dependency on
  itself: `loom = { path = ".", features = ["failpoints"] }`), `crates/loom/src/state_sync/flush.rs`
- Create: `crates/loom-store/src/state/crash_points.rs`, `crates/loom/src/state_sync/crash_points.rs`
  (each `pub const CRASH_POINTS: &[&str]`, behind `#[cfg(feature = "failpoints")]`)

**Interfaces:**
- Produces: the crash points of spec §5.7, named `store.apply.before`, `store.apply.inserted`,
  `store.apply.committed`, `sync.fetched`, `sync.reset`, `sync.written`, `sync.staged`,
  `sync.committed`, `sync.pushed`; `loom_store::state::CRASH_POINTS` and
  `loom::state_sync::CRASH_POINTS` list them.

- [ ] **Step 1:** Verify the feature plumbing first: add the features and the self
  dev-dependency, then `cargo build --release -p loom` and confirm `cargo tree -e features -p loom
  --release` (or `cargo metadata`) shows `fail/failpoints` **not** enabled, while
  `cargo test -p loom --no-run` builds with it. If Cargo refuses the self dev-dependency, stop:
  apply spec §8 risk 1's fallback and write it down as a `Ruling:` in this plan.
- [ ] **Step 2: Write the failing test** `crash_points_are_listed` (`loom` tests, feature on):
  each name of both `CRASH_POINTS` lists, configured with a counting `fail::cfg_callback`, is hit
  at least once by one `apply` plus one `flush` that commits.
- [ ] **Step 3:** Add the `fail::fail_point!` calls at the named places.
- [ ] **Step 4:** `cargo test -p loom -p loom-store` → PASS; `cargo clippy --workspace
  --all-targets --locked -- -D warnings` clean.
- [ ] **Step 5: Commit** `test(loom): crash points at every lasting step of a move and a flush`.
  The test carries `// AC: TU-02.4`.

### Task 10: The crash test

**Files:**
- Create: `crates/loom/tests/crash.rs`, `crates/loom/tests/crash/{script.rs,driver.rs,compare.rs}`

**Interfaces:**
- Consumes: Tasks 3–9 and the fixture.
- Produces (test-only): `script::steps() -> Vec<Step>` with `Step::Move(MoveRequest)`,
  `Step::Flush`, `Step::JannCommit` (spec §5.7; about 30 moves, a flush after every 3 to 4, one
  `JannCommit` between two flushes; keys `script:<n>`; causes `Cause::Scripted`, actors mixed);
  `driver::run(db_url, clone, remote) -> Result<(), anyhow::Error>` (applies every step from the
  first: `apply` errors other than a returned stored event fail it; `JannCommit` pushes from its
  own clone unless the remote already holds Jann's file; calls `verify()` first);
  `compare::State { events, current, remote_state_tree, loom_commit_paths, jann_file }` with
  `PartialEq` and a readable `Debug` diff.

- [ ] **Step 1: Write the test** `killed_at_every_point_ends_like_the_reference` (`// AC: TU-02.4`):
  1. Reference: spawn the child (`std::env::current_exe()`, args `crash_child --exact
     --nocapture`, env `LOOM_CRASH_ROLE=count`, the database URL and paths) on a fresh `TestDb`
     and fresh remote; it sets a counting callback on every crash point, runs the driver, and
     prints one `HIT <name>` line per hit. Collect the hits and `compare::State`.
  2. For each hit `n`: fresh `TestDb` and remote; child with `LOOM_CRASH_ROLE=abort` and
     `LOOM_CRASH_AT=<n>` (its callback calls `std::process::abort()` at the n-th hit); assert it
     died abnormally; then a child with `LOOM_CRASH_ROLE=plain` (the restart) must exit 0; read
     `compare::State`; assert equal to the reference, naming `n` and the point on failure.
  3. Assert the number of hits is the reference count (no hit was skipped) and drop every
     database.
  The child entry point is the test `crash_child`, which returns at once when `LOOM_CRASH_ROLE`
  is unset.
- [ ] **Step 2:** `cargo test -p loom --test crash` → FAIL (no driver).
- [ ] **Step 3: Implement** the script, driver and comparison. The sync runs with `interval` zero
  and the `SystemClock`; flushes are the script's `Flush` steps, called directly.
- [ ] **Step 4:** `cargo nextest run -p loom --test crash` → PASS. Note its run time; above two
  minutes, shorten the script (fewer stories), never the crash points (spec §8 risk 2).
- [ ] **Step 5: Commit** `test(loom): a restart after a kill at any point ends like no kill`.

### Task 11: Docs, the gate, the PR

**Files:**
- Modify: `crates/loom-core/README.md` (the machines and their tables' place), `crates/loom-store/README.md`
  (the state tables, `apply`'s guarantees, the listener; the test database via `cargo xtask db up`
  once Task 1 merged, the manual line kept until then), `crates/loom-plan/README.md` (`mirror`),
  `crates/loom/README.md` (the library, the sync, the crash test), `docs/trial/P02-store-and-state-machines.md`

- [ ] **Step 1:** Update the READMEs. Commit `docs(store): document the state store and the mirror sync`.
- [ ] **Step 2:** Run the full local gate: `cargo xtask gate` (with `LOOM_TEST_DATABASE_URL` set
  if Task 1 hasn't merged). Read the table: every part passes, `ac-trace` lists TU-02.1 to
  TU-02.4 with tests, coverage at or above the floors. Fix and rerun until it does; never weaken a
  check.
- [ ] **Step 3:** Push and open the PR `feat(store): the store and the state machines (P02)` with
  the template filled: every AC with its tests, every `Ruling:` (the plan's Task 6 clock ruling and
  any gap ruled), the gate table, the link to Task 1's gate PR. Don't enable auto-merge (the
  review step does that).
- [ ] **Step 4:** Fill step 2 of the trial record (tokens, cost, wall time, plan gaps raised,
  plan changes allowed) and commit `docs(trial): P02 implementation numbers`.
