# 0056 · Checks run inside the worker: P22

Date: 22 Dec 2026 · Decided by: Jann · Surfaced by: P05's implementation (passed on to P07's
refinement at Jann's request)

## Decision

**Goal: fast checks.** A worker runs every check its repo declares inside its own container while
it works, so it never pushes just to see whether something passes. GitHub's CI runs last and only
confirms; it is never the loop a worker waits on.

A new stage-1 phase, **P22 · Checks inside the worker**, builds it after P07, in parallel with P08
(they touch different parts: the run container, the contract's check format and the verdict, against
the scheduler and budget). Its ACs are TU-22.1–22.13 in the umbrella:
- **Declared needs:** every check states what it needs.
- **Nested runtime:** the run provides those needs inside its container, with nested rootless Podman
  and a throwaway PostgreSQL, and no route to private addresses.
- **Audit and verdict:** the audit probes the checks in the worker image, and the verdict runs them
  before a push.
- **CI wait** is recorded per run.
- **Same verdict** locally and in CI.
- **Time budgets** per check, flagged when exceeded.
- **First-push target:** at least 90 % of story PRs green on their first CI push.
- **Warm build state** per toolchain and lockfile.
- **Two test tiers:** fast, and `slow_`, affected-only, theos-editor's rule. A fast test over its
  limit fails.
- **Flaky tests fail,** and so do tests that leave processes behind.
- **Three new weakening rules:** an assertion-free test, a changed golden or snapshot file, and a
  deleted proptest regression file.

The kit's implementer and fixer overlays get a test-writing guideline:
- fast tests by default;
- full-size runs as `slow_` tests, each with a fast sibling;
- seeded portable RNGs, and no wall clock in logic;
- nondeterministic services behind traits with fakes;
- one heavy test per concern.

## Why

In P05's implementation, workers couldn't run Loom's own Linux-only checks (Podman, PostgreSQL), so
they pushed and waited 10–15 minutes per CI run. Research on Loom's CI (22 Dec 2026) measured 4.7
to 9.5 minutes per run and 70 % of PRs green on their first push. The failures were almost all
Linux-only problems a local Linux gate would have caught: rustdoc, unix-only dead code, the coverage
floor, and Linux-only tests.

## Options considered

- **Inside P07** (Jann's first lean): P07 is already as large as P05, and the topic belongs to the
  run container and the contract, not to merging.
- **Inside P08**: smaller, but the topic doesn't fit scheduling and budget.

## Consequences

- **Umbrella:** §9 gets the phase, its entry and the stage-1 order (P07 → P08 and P22 in parallel →
  P10).
- **`CLAUDE.md`'s** stage order changes.
- **Evidence:** the research is in `docs/research/fast-checks.md` and
  `docs/research/theos-rust-practices.md`. The second also lists what belongs in the Theos
  components' own directives (Jann's planning work), not in Loom.
