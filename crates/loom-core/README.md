# loom-core

Loom's library for the domain and its state machines.

- `state`: the lifecycle states (umbrella §3.2), serialized in kebab-case, and the state machines
  of epics and stories.
  - `EpicState`: `intake`, `slicing`, `active`, `blocked`, `done`.
  - `StoryState`: `queued`, `refining`, `refined`, `implementing`, `in-review`, `blocked`,
    `merged`.
  - `EpicStatus` and `StoryStatus`: a state plus, for a blocked item, the state it left
    (`Blocked { from }`; a story can't be blocked out of `merged`, and the type says so).
    `EpicStatus::next(current, to)` and `StoryStatus::next(current, to)` return the new status
    or an `IllegalTransition`. `current` is `None` for an item not seen yet.
  - `Actor` and `Cause` say who moved an item and why; `ItemRef` names an item (project, kind,
    key); `ItemStatus` and `ItemSnapshot` are an item's status and its stored form.

  The transition tables are in
  [`docs/specs/phases/P02-store-and-state-machines.md`](../../docs/specs/phases/P02-store-and-state-machines.md)
  §5.2. The rules are one `match` per machine (`state/epic.rs`, `state/story.rs`). The crate
  does no I/O; `loom-store` stores the moves.
- `run`: the domain types of a run (`RunId`, `RunEvent`, `StopCause`, `Usage`, `CapKind`) and the
  `RawStreamStore` and `PriceListStore` traits the run runtime stores through. It has no
  database or runtime dependency.

  A run's events, in order: the prelude (`Kit`, `Image`, `CliVersion`, perhaps
  `CliUpdateFailed`), then one event per line of the CLI's stream (`Init`, `Assistant`, `User`,
  `System`, `RateLimitStatus`, `RateLimited`, `AuthFailed`, `Result`, `Unknown` for a type Loom
  does not know), with `Egress` events from the run's proxy in between, perhaps a
  `SpendMismatch`, and last `RunEnded` with its `StopCause`. `loom-run` produces them;
  `loom-store` keeps the raw stream they came from.
- `component`: a component's status. `ComponentStatus` is `Active` or `Paused { causes }`; a
  `PauseCause` is `Drift { rules }`, `Jann` or `RedMain`. `causes` is sorted by kind with at most
  one per kind; build it through `with` (add or replace by kind) and `without` (remove a
  `PauseKind`; the last one gives `Active`). `may_start(status, purpose)` lets any run start on
  an active component, and only a compliance run on one paused by drift alone.
  `ComponentRef` and `ComponentSnapshot` name a component and store its status.

- `kit`: the contract between Loom and the workflow kit (phase P04). Both sides agree on these
  and nothing else.
  - `Role`: `slicer`, `refiner`, `implementer` (kebab-case on the wire, `Display`/`FromStr`).
  - `Brief` (`BriefStory`, `BriefCriterion`): the run brief a worker reads from the file
    `LOOM_BRIEF` names. `format` is `BRIEF_FORMAT` (1), `role`, `decider_tool`; a refiner or
    implementer brief adds `story`, `design_path` and `plan_path` (repo-relative), a slicer brief
    `output_dir` (absolute, in the container) and `epic` (repo-relative). Unknown fields are
    refused. `loom-plan` builds it.
  - `AskDecider` (`AskKind`: `question` or `approval`; `AskOption`) and `DeciderReply`
    (`Outcome`: `answered`, `approved`, `returned`, `escalated`; `DecidedBy`: `decider`,
    `stand-in`, `jann`): the input and the reply of the MCP tool `DECIDER_TOOL`
    (`mcp__loom__ask_decider`). The decider itself is a later phase.
  - `WORKER_DISALLOWED_TOOLS`: `AskUserQuestion`, `EnterPlanMode`, `ExitPlanMode`, the tools that
    wait for a human. `REMOVED_SKILLS`: the six `BMad` skills the kit removes. `LOOM_POINTER`: the
    sentence the kit says to any request to build, implement, test or review code.
  - `ENV_ROLE` (`LOOM_ROLE`) and `ENV_BRIEF` (`LOOM_BRIEF`): the environment variables of a worker
    run. Without a role the kit's hooks do nothing (a planning session).
  - `schemas()`: the JSON Schemas `brief`, `ask-decider` and `decider-reply`; `loom kit schemas`
    writes them.
- `schema_files`: `write_schemas(dir, schemas, suffix)`, the one writer every `schemas` command
  uses (pretty JSON, LF, trailing newline).

P05 (story loop) added:

- `reconcile`: the reconciler's rules as one pure function. `Facts` (the epics, stories, runs,
  pull requests and verdicts of a pass) go into `next_steps`, which returns the `Step`s that move
  items on (`rules/epic.rs`, `rules/story.rs`), at most one step per item and pass. `failure`
  reads a role's runs since its last pass or escalation and decides start, wait, settle, retry or
  block. A run that ended and is not captured and judged yet is `Unsettled`, and `Step::Settle` comes
  before anything else of its item;
  an escalation is an input to it (the run's `Escalated` outcome), never its decision. It does no
  I/O and reads no clock.
- `reconcile::holds`: a place that Loom found broken is held, and no step that needs it goes. `needs`
  is the one table from a step to its places (and to those it only touches, where only a hold of its own
  kind stops it); `gate` lets one step of the kind that failed try again
  when it is due. When several could, one that carries no other due hold goes first, and the rest take
  turns (`rules/turns.rs`), so a shared place that works again is found out. `decide` also
  returns what was tried, what is held back, and which holds are over.
- `reconcile::row`: an item whose paid runs Loom itself keeps ending rests longer before each next
  one (`row_wait`, up to a day) and is never blocked for it.
- `decider`: the seam for the human or the decider. The `Decider` trait, `DeciderContext` (with the
  run's brief), and the `Verdict`s for intake and slicing review.
- `state::Target`: what a step moves (epic or story), re-exported by `loom-store`.
- `kit::Brief` is format 2: it adds `run_id`, `story_runs` (the story's runs since its last restart
  from `queued`) and `plan_root`, and `Brief::parse` refuses a brief of another format.
