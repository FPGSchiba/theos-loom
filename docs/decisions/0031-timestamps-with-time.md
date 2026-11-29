# 0031 · Timestamps use the `time` crate, not `chrono`

Date: 29 Nov 2026 · Decided by: Jann · Surfaced by: P02 implementation (a plan gap)

## Decision

Loom's timestamps (first: the time of a state event, `StoredEvent.at`) use the `time` crate,
read and written through sqlx's own `time` feature. `chrono` is not used: `cargo deny` refuses it
because of RUSTSEC-2026-0543 (chrono is unmaintained, all versions affected). P02's plan named
`chrono`; the plan now names `time`.

## Options considered

- **`jiff` with the `jiff-sqlx` crate**: the advisory's suggestion, but sqlx 0.8 has no `jiff`
  feature, so it needs one more third-party glue crate.
- **Keep `chrono` and ignore the advisory** in `deny.toml`: a protected change that keeps an
  unmaintained crate in the build.

## Consequences

- No `deny.toml` change.
- Later phases that need dates or times use `time` too.
