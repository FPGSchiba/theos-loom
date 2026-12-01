# 0033 · P06 builds the rules behind interfaces, and the Loom GitHub App now

Date: 1 Dec 2026 · Decided by: Jann · Surfaced by: P06 refinement

## Decision

P06 builds every rule of the repo contract and connects to what later phases bring through narrow
interfaces, faked in its tests: which PRs Loom made (P05's run records), and Jann's approval of a
PR (P07's `loom-approval`). The Loom GitHub App is built for real in P06: Jann creates it, Loom
authenticates as it, posts `loom-contract` and reads branch protection and repo settings with it,
so the audit needs no token of Jann's. A live test against a sandbox repo proves the posting; it is
ignored by default and Jann runs it by hand. P06's implementation ships step-by-step instructions
for setting up the App.

## Options considered

- **Interfaces with fakes only, the App in P07**: a smaller phase, but "posted by the App"
  (TU-06.3) stays unproven against GitHub until TU-07.2.
- **Build the run records and the approval flow too**: overlaps P05 and P07.
- **Wait until P05 has merged**: P06 would stand still; nothing in the umbrella makes it wait.

## Consequences

- Jann creates the App (permissions: Checks read and write; Contents, Pull requests, Metadata and
  Administration read) and a sandbox repo, following `crates/loom-gate/README.md`.
- P07 adds `loom-review`, `loom-approval` and the pinning of the three checks to the App.
- P05 implements the run lookup and writes Loom's trailers (`Loom-Story`, `Loom-Run`).
