# 0059 · The worker's token is limited by GitHub, not by trust

Date: 23 Dec 2026 · Decided by: Jann · Surfaced by: the research pass of P05's addendum (decision
0058)

## Decision

A worker holds a long-lived fine-grained token (T4) and reaches the public web, so it can copy the
token out and use it after its verdict: push new commits to any branch it can write, push tags,
comment on PRs. Loom limits what that token can achieve on GitHub's side:

- **Only the judged commit merges.** Loom's merge passes the commit its checks and review judged
  (`gh pr merge --match-head-commit <sha>`). Built in P07.
- **A ruleset limits branches and tags.** The repo contract's R3 also requires a ruleset on every
  component repo: branches may be created or pushed only under `story/**` and `loom/**` (besides
  merges to the default branch through a PR), and tags may not be created, updated or deleted. P06's
  audit reports it missing as drift. Built in P07, with the contract text in its spec PR.
- **Short-lived per-run credentials come later** (umbrella §11).

Jann: "Let's go option A. Sounds enough for now."

## Options considered

- **Short-lived per-run tokens now**, from a second, worker-only GitHub App (one repository,
  contents and pull requests, one hour): the strongest, but commits and PRs would appear as the
  App, not as Jann, which changes T4 and needs its own umbrella change and phase.
- **Nothing beyond T4a**: the required checks are pinned to the App per commit, so a later push
  can't merge unchecked, but a stolen token could still push to other branches and tags.

## Consequences

- P07's spec: `--match-head-commit` on every merge; R3's ruleset in `docs/repo-contract.md` and in
  the audit.
- Umbrella §11: short-lived per-run credentials.
