# 0027 · The kit's behaviour is enforced in code, plus one live test run by hand

Date: 29 Nov 2026 · Decided by: Jann · Surfaced by: P04 refinement

## Decision

- What TU-04.4 and TU-04.6 ask of a worker (never wait for a human; the refiner's paths and
  verbatim criteria; the implementer's PR) is enforced in code: kit hooks that block the tools
  that wait for a human and check each role's output, plus CLI flags Loom passes. Loom's required
  tests feed them fake inputs, with no model.
- On top, a live test runs a refiner and an implementer with a real model on a sandbox story. It
  is a local Rust test, ignored by default, that Jann starts himself on a Linux box with Podman.
  No Claude token goes to GitHub.
- P04 builds the live test; its first run comes after P04's implementation and review, because
  the session that refined P04 couldn't load plugins under its login. A failure becomes a
  follow-up PR.

## Options considered

- **Code enforcement only:** cheap and deterministic, but nothing would show the whole chain
  working with a real model.
- **A hand-started GitHub Actions workflow for the live test:** one click, but Jann's personal
  Claude token would become a secret in a public repo, and hosted runners don't match the home
  server's Podman.

## Consequences

P04's PR can merge before the live test has run. The trial record notes its result.
