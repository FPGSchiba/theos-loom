# P02 · Store and state machines — phase spec

Status: approved by Jann (decider approval, trial step 1) · 29 Nov 2026
Source: `docs/specs/00-umbrella.md` §9 P02, with §3.2 (who writes what) and T4b, T5, T6.
Scope and acceptance criteria come from there; this spec decides how.

## 1. Goal

After P02, Loom can move epics and stories through their lifecycle and never lose where they are:

- the epic and story state machines of umbrella §3.2 are types in `loom-core`; a move they don't
  allow can't be applied;
- every move is an event in PostgreSQL with its time, cause and actor, and the current state can
  be rebuilt from the events;
- the `_state/` mirror files in the planning repo follow the database, committed at most once a
  minute, without ever touching a file of Jann's;
- a Loom killed at any point and restarted ends in the same state as one that wasn't killed.

Nothing decides *when* to move yet: P05 drives the story loop, P11 the decider, P16 Jann's
commands. P02 is the ground they stand on (T6: all state is in git and PostgreSQL).

## 2. Acceptance criteria (verbatim from the umbrella)

**TU-02 State**
- TU-02.1 The epic and story state machines of §3.2 are encoded as types. An illegal transition
  is unrepresentable or a typed error, tested for every pair of states.
- TU-02.2 Every transition is an event in PostgreSQL with its time, cause and actor (Loom, decider
  or Jann). Current state can be rebuilt from the events.
- TU-02.3 `_state/` mirror files are written on each transition and committed to the planning
  repo, batched at most once a minute. A conflict with Jann's commits never touches his files.
- TU-02.4 After a kill at any point, a restarted Loom reaches the same state as one that wasn't
  killed (crash test over a scripted run).

## 3. Scope

**In:** the transition rules and their types in `loom-core`; the event store and the current-state
table in `loom-store`, with a migration; writing `StateMirror` files in `loom-plan`; the mirror
sync (render, commit, push, batching) in the `loom` crate, which gains a library target; crash
points and the crash test; making `loom-run`'s git runner public for the mirror sync; a separate
gate PR with the `cargo xtask db` helper (§5.8); crate READMEs.

**Out:** deciding when to move (P05, P11, P16); polling the planning repo and cloning it (P05);
run records and typed run events in PostgreSQL (P05, decision 0029); the SSE stream over the
events (P13); decision records in `decisions/` (P12); several projects at once (P09; the tables
carry a project id from the start, R-c).

**Order.** P02's implementation starts after P03 (PR #15) has merged: it builds on P03's
`loom-store` (its migration, `TestDb`, the `LOOM_TEST_DATABASE_URL` convention) and on
`loom-run`'s git runner. The `cargo xtask db` gate PR (§5.8) goes first, so the local gate starts
its own database before P02's tests need one.

## 4. Decisions

### 4.1 Decided by Jann (refinement, 29 Nov 2026)

| # | Decision | Record |
|---|---|---|
| D1 | The transitions of §5.2: a `blocked` item remembers the state it left and returns there; a story can also restart from `queued`; a ready epic Jann changes goes back to `intake`; `merged` is final; no backward steps inside the flow. | 0027 |
| D2 | A `cargo xtask db` helper starts a throwaway PostgreSQL; the gate's `test` part starts one when `LOOM_TEST_DATABASE_URL` isn't set. It is its own protected PR, before P02's implementation. | 0028 |
| D3 | Run records and typed run events go to PostgreSQL in P05, not P02. P02's causes carry an optional run id. P03's spec (§7) says "P02 stores run events"; that now means P05. | 0029 |
| D4 | The event table is the truth, with a current-state table written in the same transaction; the crash test kills a child process at every named crash point; the mirror is regenerated from the database on top of the latest `origin/main`, never merged or rebased. | 0030 |

### 4.2 Claude's calls (Rulings, for Jann to check)

- **R-a The rules ignore the actor.** Whether a move is legal depends only on the states; the
  actor is recorded, not checked. Who may ask for a move is decided where the move is asked for
  (P05's loop, P16's commands). — One concern per module. — Cost if wrong: an actor check is one
  more function beside the rules.
- **R-b Two layers of state types.** P01's `EpicState` and `StoryState` stay the plain names (the
  mirror's format). P02 adds `EpicStatus` and `StoryStatus`, where `Blocked { from }` holds the
  state it left, typed so that "blocked from blocked" or "blocked from merged" can't be built.
  Each status maps to its plain state. — TU-02.1 "unrepresentable" where the type can carry it,
  a typed error for the rest. — Cost: none known.
- **R-c Every row carries a project id** (the `id` of `loom.toml`). — Keys are unique per project
  (decision 0024), and P09 must not need a data migration. — Cost: one column.
- **R-d Causes are a typed enum** (`loom_core::state::Cause`), stored as `jsonb`, with an
  optional run id, PR number, commit, decision record or note per variant (§5.3). Later phases
  add variants. — The activity log and P11 need to read them; free text can't be queried. — Cost:
  a variant per new kind of cause, one line each.
- **R-e Idempotency keys.** Every move is requested with a key unique in the project (the caller
  builds it from what triggered it, e.g. `run:<id>:finished`). Asking again with the same key and
  the same move returns the stored event; the same key with another move is a typed error. — A
  restarted Loom repeats its last step without knowing whether the commit landed (TU-02.4). —
  Cost: callers must build stable keys; P05 owns that.
- **R-f An item's identity is fixed by its first event**: project, kind, key, component, and for
  a story its epic key (or none for a backlog story). A later move can't change it. — The mirror
  file of an item must not move between files silently. — Cost if wrong: a story moved between
  epics by Jann needs a "re-home" event; P05 finds out.
- **R-g "Written on each transition" means each transition reaches its mirror file in the next
  flush.** A flush renders every mirror file from the database, so one flush carries every move
  since the last one; commits are at least 60 s apart. Files are not written between flushes. —
  Writing the clone between flushes would be thrown away by the next regeneration (D4). — Cost if
  wrong: a write per move into the clone, unused.
- **R-h Loom owns `_state/` whole.** A flush writes every file of the current state and deletes
  any other file under `_state/`. — Umbrella §3.2: `_state/` is written only by Loom. — Cost if
  wrong: a hand-edited file there is overwritten (it would have been anyway).
- **R-i The mirror sync takes an existing clone.** It is given a local clone of the planning repo
  and the remote's name and branch; cloning and polling are P05's. Commits use the clone's git
  identity (Jann's, T4; P19 sets it on the server). — Cost: none known.
- **R-j The git runner of `loom-run` becomes public** (`loom_run::git`) and the mirror sync uses
  it. — One place runs git (T5, directive 2). — Cost if wrong: it moves to a module of its own
  later.
- **R-k The verification at start is a function, not a start-up step.** `StateStore::verify()`
  rebuilds every item from its events and compares it with the current-state table; a difference
  is `StoreError::Diverged` naming the item. P05's server start calls it; the crash test calls it
  after every restart. — No server exists yet. — Cost: none.
- **R-l Crash points use the `fail` crate**, compiled in only with a `failpoints` feature that
  only the tests enable. A release build has none. — Directive 2; it is the standard crate for
  this. — Cost if wrong: see risk 1 in §8.
- **R-m The flush interval is configurable** (default 60 s, never below it outside tests); the
  batching test uses tokio's paused clock, and the crash test flushes by explicit steps of its
  script. — Tests can't wait a minute per flush. — Cost: none.
- **R-n The sync is woken through PostgreSQL**, not an in-process signal: `apply` runs
  `pg_notify('loom_state', project)` inside its transaction (delivered only on commit), and the
  sync listens with `sqlx::postgres::PgListener`. On a lost connection it reconnects and flushes
  once. — A move applied by any process (a CLI command in P16, a second worker of P05) reaches
  git without the server knowing about it. — Cost: none known; `sqlx` ships the listener.
- **R-o The sync's clone is its own.** No other part of Loom reads or writes it; P05's poller
  keeps its own clone. — The sync runs `git reset --hard`, which would race a reader. — Cost: one
  more clone of a small repo.
- **R-p The mirror covers only items that still exist in the planning repo.** At each flush the
  sync reads the freshly reset clone with `loom_plan::read` and renders only the epics and stories
  whose keys it finds there, in the component it finds them in. Items Jann deleted or renamed keep
  their events in PostgreSQL but leave `_state/`. — P01's `check` refuses a `_state` file or key
  naming no epic or story, so mirroring them would make Jann's repo fail by Loom's doing. What
  happens to the work of a deleted item is P05's. — Cost if wrong: a deleted item's last state is
  only in PostgreSQL, not in git.
- **R-q The one-commit-a-minute bound holds across restarts.** Before committing, the sync reads
  the committer time of the last commit that touched `_state/` on the remote branch
  (`git log -1 --format=%ct -- _state`) and waits until the interval has passed since then; the
  flush at start does the same. — "At most once a minute" is about Jann's repo, and a Loom
  crashing in a loop must not flood it. The time lives in git, nothing new to persist (T6). —
  Cost: none known.
- **R-r A story needs its epic first.** A story's first event naming an epic key that has no
  state in that project and component is `StoreError::UnknownEpic`. — The mirror file of a story
  belongs to its epic's file. P05 orders its first events accordingly. — Cost: one error variant.
- **R-s Order of the work in the implementation session.** The `cargo xtask db` gate PR (§5.8)
  is the first task, in its own worktree and branch, and is opened before P02's own tasks start;
  they don't wait for its merge. Until it merges, P02's tests run locally against a database
  started by hand (or by the gate branch's `cargo xtask db up`) through `LOOM_TEST_DATABASE_URL`.
  P02's PR doesn't depend on the gate PR. — Nothing waits on Jann's approval for longer than it
  has to. — Cost: none.

## 5. Design

### 5.1 Crates and modules

| Part | Does | Built with |
|---|---|---|
| `loom-core::state` | adds to P01's `EpicState`/`StoryState`: `EpicStatus`, `StoryStatus`, the transition rules (`apply`), `IllegalTransition`, `Actor`, `Cause`, `ItemRef`, `Move` | plain Rust, `serde`, `thiserror` |
| `loom-store::state` | `StateStore` on PostgreSQL: `apply(request)`, `current(item)`, `snapshot(project)`, `events(item)`, `rebuild(item)`, `verify()` | `sqlx` (runtime queries, as P03) |
| `loom-store` migration | `0002_state.sql`: `state_events` and `current_state` | `sqlx migrate` |
| `loom-plan::mirror` | renders the mirror files of a project from a snapshot: path → TOML text, through `StateMirror` (which gains `Serialize`) | `serde`, `toml` |
| `loom::state_sync` | the flusher: waits for moves, batches, writes the files into the clone, commits only `_state/`, pushes, retries on a rejected push | `sqlx::postgres::PgListener`, `tokio::time`, `loom_plan::read`, `loom_run::git` |
| crash points | `fail_point!` at every lasting step of `loom-store::state` and `loom::state_sync` | `fail`, feature `failpoints` |
| crash test | `crates/loom/tests/crash.rs`: the scripted run, the child process, the comparison | `tempfile`, `TestDb`, the git CLI |

The `loom` crate gains `src/lib.rs` (the server's modules live there; `main.rs` stays the CLI).
`loom-store` gains a dependency on nothing new besides `fail` (optional) and `serde_json`;
`loom` gains `loom-store`, `loom-run`, `tokio` and `fail` (optional).

### 5.2 The state machines

Plain states are P01's. `—` is "not seen yet" (the item's first event).

**Epic** (`EpicStatus`: `Intake`, `Slicing`, `Active`, `Blocked { from: EpicWork }`, `Done`, where
`EpicWork` is `Intake | Slicing | Active`)

| From | Allowed to |
|---|---|
| — | `intake` |
| `intake` | `slicing` (no stories), `active` (has stories), `blocked` |
| `slicing` | `active`, `blocked` |
| `active` | `done`, `intake` (Jann changed the ready epic), `blocked` |
| `blocked` | the state it left, `intake` (Jann changed the epic) |
| `done` | `intake` (Jann changed the epic, e.g. added a story) |

**Story** (`StoryStatus`: `Queued`, `Refining`, `Refined`, `Implementing`, `InReview`,
`Blocked { from: StoryWork }`, `Merged`, where `StoryWork` is every state but `blocked` and
`merged`)

| From | Allowed to |
|---|---|
| — | `queued` |
| `queued` | `refining`, `blocked` |
| `refining` | `refined`, `queued`, `blocked` |
| `refined` | `implementing`, `queued`, `blocked` |
| `implementing` | `in-review`, `queued`, `blocked` |
| `in-review` | `merged`, `queued`, `blocked` |
| `blocked` | the state it left, `queued` |
| `merged` | nothing |

A move to `blocked` stores where it came from; a move out of `blocked` to anything but the stored
state or the restart target is illegal. A move to the state the item is already in is illegal (a
retry is a new run, not a move). Moves are asked for by target plain state:
`EpicStatus::apply(self, EpicState) -> Result<EpicStatus, IllegalTransition>` and the same for
stories; `IllegalTransition` names the item kind, the from and the to.

### 5.3 Events, causes, actors

`Actor`: `Loom`, `Decider`, `Jann`.

`Cause` (first variants; each may carry the references in brackets):
`EpicSeen` [commit], `EpicChanged` [commit], `IntakeAccepted`, `SlicingMerged` [PR],
`RunStarted` [run], `RunSucceeded` [run], `RunFailed` [run, note], `PrOpened` [PR],
`PrMerged` [PR, commit], `Blocked` [run, note], `Unblocked` [decision record, note],
`Restarted` [note], `StoriesMerged`, `Scripted` [note] (tests and the crash script). Serialized
with a `kind` tag, kebab-case.

`ItemRef`: project, kind (`epic` / `story`), key, component, and for a story its epic key or none.

A **move request** is: item, target state, actor, cause, idempotency key.

### 5.4 Tables (`0002_state.sql`)

```sql
create table state_events (
    id bigint generated always as identity primary key,
    project text not null,
    kind text not null check (kind in ('epic', 'story')),
    key text not null,
    seq integer not null,                 -- 1 for the item's first event, +1 per move
    component text not null,
    epic_key text,                        -- stories only; null for backlog stories
    from_state text,                      -- null on the first event
    to_state text not null,
    blocked_from text,                    -- set when to_state is 'blocked'
    actor text not null check (actor in ('loom', 'decider', 'jann')),
    cause jsonb not null,
    idempotency_key text not null,
    at timestamptz not null default now(),
    unique (project, kind, key, seq),
    unique (project, idempotency_key)
);
create table current_state (
    project text not null,
    kind text not null,
    key text not null,
    component text not null,
    epic_key text,
    state text not null,
    blocked_from text,
    seq integer not null,
    primary key (project, kind, key)
);
```

The builder may adjust names and add indexes; the two unique constraints and "one transaction per
move" are the design.

**`apply(request)`**, in one transaction:
1. If an event with this project and idempotency key exists: the same item and target returns it;
   anything else is `StoreError::IdempotencyMismatch`.
2. Lock the item's `current_state` row (`select … for update`); none means "not seen yet". A
   story seen for the first time needs its epic's row (R-r).
3. Run the transition rule of §5.2; illegal is `StoreError::Illegal(IllegalTransition)`.
4. Insert the event with `seq + 1`, upsert `current_state`, `pg_notify('loom_state', project)`
   (R-n), commit.

Two first events for one new item race on the unique `seq`; the loser gets
`StoreError::Conflict` and the caller asks again. **Rebuild** folds an item's events in `seq`
order through the same rules from "not seen" and must reach the `current_state` row; `verify()`
does it for every item of every project.

### 5.5 The mirror files

`loom-plan::mirror::render(snapshot, &PlanningRepo) -> BTreeMap<RelPath, String>` (only items
whose keys the repo has, R-p): one file per epic,
`_state/<component>/<epic key>.toml` with `format = 1`, `epic = "<state>"` and `[stories]`; one
`_state/<component>/backlog.toml` for the component's stories without an epic (P01 R-p). Output is
deterministic (sorted keys), so an unchanged state gives an unchanged file and no commit. Every
rendered file parses back with `StateMirror::parse`, and a fixture planning repo with rendered
files passes `loom plan check`.

### 5.6 The mirror sync

`StateSync` owns its clone (R-o) and listens on `loom_state` (R-n). Its loop:

1. Wait for a notification.
2. `git fetch <remote>`; `git reset --hard <remote>/<branch>` (the clone is Loom's own, nothing
   of Jann's lives in its working tree). Wait until the interval (60 s) has passed since the last
   `_state/` commit on the remote branch (R-q); fetch and reset again if it waited.
3. Read `snapshot(project)` and the clone (`loom_plan::read`), render the items that still exist
   (R-p), replace `_state/` with the rendered files (R-h).
4. `git add -A -- _state`; then check `git diff --cached --name-only`: anything outside `_state/`
   is `SyncError::OutsideState` and nothing is committed (it can't happen; the check makes it a
   rule in code). Nothing staged: done, no commit.
5. `git commit` (message `chore(state): mirror Loom's state`, with the count of items changed);
   `git push <remote> HEAD:<branch>`.
6. A rejected push (Jann pushed meanwhile): back to step 2, up to 5 times within one flush, then
   `SyncError::PushRejected` logged and retried at the next interval. Never merge, rebase or
   force.

At start, the sync runs one flush unconditionally, so a state committed to PostgreSQL before a
crash reaches git after the restart.

### 5.7 The crash test (TU-02.4)

**The scripted run** (`crates/loom/tests/crash/script.rs`): a made-up project with one component,
one epic and three stories, as a list of steps: moves (epic `intake` → `active`; each story
through `queued` … `merged`; one story blocked and unblocked; one restarted to `queued`; Jann
changing the epic → `intake` → `active`; epic `done`), explicit flushes after every few moves,
and one commit by "Jann" to a non-`_state` file of the remote between two flushes. Each move has
a fixed idempotency key `script:<step>`.

**The driver** applies the steps in order. A restarted driver starts from step 1 again: moves
already stored return their stored event (R-e), and flushes regenerate (D4). So the driver needs
no progress file of its own; the database and git are its whole state (T6).

**Crash points** (named, `fail_point!`): in `apply` before the transaction, after the event
insert, after the commit; in the sync after fetch, after reset, after writing files, after
`git add`, after `git commit`, after `git push`.

**The test:**
1. Reference: run the script once in a child process with a counting callback on every crash
   point; it records the ordered list of hits (`name#occurrence`). Read the final state.
2. For each hit *n*: fresh database, fresh bare remote and clone; run the child configured to
   `abort()` at hit *n*; then run it again without crash points (the restart), which calls
   `verify()` first and then finishes the script.
3. Compare with the reference: every item's events (kind, key, seq, from, to, blocked-from,
   actor, cause; not ids or times), `current_state`, the remote's `_state/` tree, and that every
   commit Loom made on the remote touches only `_state/` while Jann's file is byte for byte his.

The child is the test binary itself, run again with an environment variable that selects the
child role (no extra binary target). `abort()` is a real kill: no destructor, no flush, an open
transaction rolled back by PostgreSQL, a half-done git command left as it lies.

### 5.8 The `cargo xtask db` gate PR (decision 0028)

A separate PR on `gate/xtask-db`, before P02's implementation; it touches only protected paths
(`xtask/**`, `gate/**`, `docs/gate.md`, the crate README's pointer is in P02's PR) and waits for
Jann:

- `cargo xtask db up` starts `postgres:18` (pinned by digest in `gate/tools.toml`, as decision
  0014 does for container tests) in Docker or Podman, whichever is on `PATH` (Docker first), on a
  free local port, with a throwaway password, waits for `pg_isready`, and prints the
  `LOOM_TEST_DATABASE_URL`. `cargo xtask db down` removes it. The container carries a label so
  `down` finds only its own.
- The gate's `test` and `coverage` parts: when `LOOM_TEST_DATABASE_URL` is set (CI), nothing
  changes. When it isn't, they start one as `db up` does, set the variable for the test
  processes, and remove the container when they end, also on failure. No container runtime: the
  part fails and says to start one or set the variable; it never skips the tests.
- `docs/gate.md` §1 describes it; the `tools` part checks the runtime only when it is needed.

### 5.9 Tests and CI

- Unit tests next to the rules: every (from, to) pair for both machines, including every
  `Blocked { from }` and "not seen", against the tables of §5.2.
- `loom-store` behaviour tests against `TestDb`: apply, idempotency (same and mismatching),
  conflict on a racing first event, rebuild, `verify()` finding a hand-corrupted row.
- `loom-plan` tests: render round trip, determinism, a fixture repo with rendered files passing
  `check`.
- `loom` tests: the sync against a bare remote in a temp dir (only `_state/` committed; a push
  rejected by a concurrent commit is redone and Jann's file is unchanged; nothing staged means no
  commit; batching with tokio's paused clock: many moves inside a minute give one commit, and two
  flushes are never less than 60 s apart; a restarted sync waits out the interval of the last
  `_state/` commit (R-q); a move applied through a second pool wakes the sync (R-n); an item
  deleted from the repo leaves `_state/` and the result passes `check` (R-p)); the crash test
  (its interval is set to zero, flushes are explicit steps).
- No workflow change: CI already has the PostgreSQL service and git.

## 6. How each AC is proven

| AC | Proof |
|---|---|
| TU-02.1 | Unit tests over every pair of plain states for both machines (plus "not seen" and every blocked origin), each against §5.2; illegal pairs give `IllegalTransition` naming from and to; `Blocked { from }` can't be built from `blocked` or `merged`/`done` (the type doesn't allow it; a compile-time check is a doc test with `compile_fail`). |
| TU-02.2 | `loom-store` tests: each applied move is one row with time, cause and actor; all three actors stored and read back; `rebuild` of every item equals `current_state` after a mixed sequence; `verify()` reports a corrupted row. |
| TU-02.3 | `loom` sync tests: moves appear in the remote's `_state/` after a flush, one commit per batch, commits ≥ 60 s apart (paused clock); Loom's commits touch only `_state/`; a concurrent commit of Jann's makes the push retry and his file is unchanged; rendered files parse with `StateMirror::parse` and pass `loom plan check`. |
| TU-02.4 | The crash test of §5.7, for every crash point hit of the scripted run. |

Every test carries `// AC: TU-02.n`.

## 7. Interfaces other phases use

- `loom_core::state::{EpicStatus, StoryStatus, Actor, Cause, ItemRef, IllegalTransition}`.
- `loom_store::{StateStore, MoveRequest, StoredEvent}`: P05 drives moves; P13 streams
  `state_events` by id (the identity column is the SSE event id); P14 and P20 read
  `current_state`.
- `loom::state_sync::StateSync`: P05's server starts it with the planning repo's clone.
- `loom_plan::mirror::render`.
- The `fail` crash-point pattern and the crash-test child role, for later crash tests.

## 8. Risks

1. **Enabling `failpoints` only in tests.** The `loom` crate's tests need its own library built
   with the feature. A dev-dependency of a crate on itself with a feature is the usual trick; if
   Cargo or nextest refuses it, the crash points stay in `loom-store` and `loom-run`-free modules
   and the flusher moves into a library crate whose tests enable the feature, recorded as a
   Ruling. Never a crash point compiled into a release build.
2. **Crash-test run time.** About 30 moves and 10 flushes give roughly 100 crash points, each a
   child run with a fresh database. If the test takes more than a minute or two, shorten the
   script (fewer stories), not the set of crash points.
3. **SSE ordering (P13).** Identity values can commit out of order under concurrent moves, so a
   reader resuming "after id N" could miss an event that committed late. P02 serializes moves
   per item only. Noted for P13; not P02's to solve.
4. **P03 not merged yet.** P02 builds on its store; if P03's PR changes `loom-store` in review,
   the plan's first task merges `main` again.

## 9. Left to the builder

Message wording; the internal split of `loom::state_sync` into files; index choices; the exact
script steps beyond §5.7; the commit message's body; how the child role's environment variable is
named.
