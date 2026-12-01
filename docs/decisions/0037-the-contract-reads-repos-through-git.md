# 0037 · The audit and the contract read repos through git

Date: 1 Dec 2026 · Decided by: Jann · Surfaced by: P06 refinement

## Decision

`loom audit` and `loom-contract` read a component repo through a local clone that Loom keeps per
component, fetching the commits they judge (T5). The GitHub API, through the Loom App, is used only
for what git can't see: repo settings, branch protection, a PR's title and body, check runs, and
posting the check. Jann accepted the calls listed in P06's spec (§4.2, R-a to R-h): one module per
rule, theos-loom's `.loom/` formats kept, `xtask` unchanged, theos-loom's audit failing R3 until
P07, R4 reporting "no story" for Jann's PRs, the `loom contract` command, audits nightly and after
a merge to a drift-paused component, and the contract document in the protected spec PR.

## Options considered

- **The GitHub API only**: no clone, but every file fetched one call at a time, rate limits on a
  large repo, and against T5.

## Consequences

- One more Loom-owned clone per component on the server.
