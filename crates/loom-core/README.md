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
