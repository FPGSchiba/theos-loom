# loom-core

Loom's library for the domain and its state machines.

- `state`: the lifecycle states (umbrella §3.2), serialized in kebab-case. There are no
  transitions yet; P02 adds them.
  - `EpicState`: `intake`, `slicing`, `active`, `blocked`, `done`.
  - `StoryState`: `queued`, `refining`, `refined`, `implementing`, `in-review`, `blocked`,
    `merged`.
- `run`: the domain types of a run (`RunId`, `RunEvent`, `StopCause`, `Usage`, `CapKind`) and the
  `RawStreamStore` and `PriceListStore` traits the run runtime stores through. It has no
  database or runtime dependency.

  A run's events, in order: the prelude (`Kit`, `Image`, `CliVersion`, perhaps
  `CliUpdateFailed`), then one event per line of the CLI's stream (`Init`, `Assistant`, `User`,
  `System`, `RateLimitStatus`, `RateLimited`, `AuthFailed`, `Result`, `Unknown` for a type Loom
  does not know), with `Egress` events from the run's proxy in between, perhaps a
  `SpendMismatch`, and last `RunEnded` with its `StopCause`. `loom-run` produces them;
  `loom-store` keeps the raw stream they came from.
