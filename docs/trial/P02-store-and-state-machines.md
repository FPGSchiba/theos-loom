# Trial record: P02 · Store and state machines

Started: 29 Nov 2026, 12:01 · Finished: –

## Step 1: Refine

| | |
|---|---|
| Tokens (in / out) | From `/cost`: Opus 5.5 128 in + 6.5M cache read + 226.7k cache write / 82.7k out; Haiku 5.5 5.3k in / 557 out. The builder-check subagent ran on Opus (81.0k tokens) |
| Cost (API-equivalent) | $4.61 (Opus $4.61, Haiku $0.0008) |
| Wall time | 6 h 47 min 56 s wall, of which 5 h 26 min idle waiting for Jann's approval of the spec (API 13 min 32 s) |
| Builder-check questions | 5 · 0 went to Jann (settled as rulings R-n to R-s: sync woken through PostgreSQL, its own clone, mirror only of items that still exist, the minute bound across restarts, a story needs its epic, order of the gate PR) |

Questions to the decider (Jann):

| # | Question | Answer | Decision record |
|---|---|---|---|
| 1 | Where does a blocked item go when unblocked: back to the state it left (A), or always restart (B)? | A | 0027 |
| 2 | The full transition tables for epic and story (re-intake when Jann changes a ready epic, restart to `queued`, `merged` final, no backward steps inside the flow, actor not checked)? | Agreed | 0027 |
| 3 | A `cargo xtask db` helper for a throwaway PostgreSQL in its own protected PR (A), or no helper (B)? | A | 0028 |
| 4 | Run records and run events in PostgreSQL: wait for P05 (A), or add the tables in P02 (B)? | A | 0029 |
| 5 | Approaches: events as truth plus a current-state table; crash points with a child process killed at each; mirror regenerated on top of the latest `main`? | Yes, the picks | 0030 |
| 6 | Approve the phase spec (rulings R-a to R-s, six of them from the builder check)? | Yes | – |
| 7 | Approve the plan (11 tasks; Task 1 is a separate gate PR; the phase spec and decisions go in their own spec PR, because `docs/` is protected)? | Yes | – |

## Step 2: Implement

| | |
|---|---|
| Tokens (in / out) | n/a in-session: the controller can't read `/cost`; Jann takes it from `/cost` at the end of the session |
| Cost (API-equivalent) | n/a, as above |
| Wall time | 29 Nov 2026 18:54 to 21:25 (about 2 h 30 min), including waits for Jann to merge PRs #19 and #20 |
| Plan gaps raised | 2 · (1) `cargo deny` refuses `chrono` (RUSTSEC-2026-0543) → Jann: use `time` (decision 0031, PR #19). (2) The plan's commit scope `loom` isn't an allowed scope (`commit-msg` refused 9 commits in a CI dry run) → Jann allowed rewording the messages and force-pushing the phase branch before the PR |
| Plan changes allowed | 1 · timestamps with `time` instead of `chrono` (3f7c487 in the plan file) |

Tasks: 11 (Task 1 the gate PR #20, merged by Jann). Implementers on Sonnet, Task 10 on Opus; task reviews on Sonnet,
Tasks 7, 8 and 10 on Opus. Review findings fixed per task: Task 3 (identity mismatch), Task 4 (verify in one snapshot),
Task 5 (project filter), Task 7 (git config pinned, 7 minors), Task 8 (2 Important: real sleeps in tests, no retry of
a failed flush), Task 10 (CI run time measured, stricter abort checks). A CI dry run (workflow_dispatch) before the
PR found a rustdoc link and a coverage drop in `loom` and `loom-store`, both fixed.

## Step 3: Review

PR #22 was merged at 29 Nov 2026 20:32, before this step ran. The review loop ran on the squash commit
96fb894; its fixes went in through PR #24 (`fix/p02-review-fixes`; #23 was closed because its branch slug and two commit messages failed the naming checks). Reviewers on Opus, fix subagents on Sonnet.

| Round | Critical | Important | Minor | Notes |
|---|---|---|---|---|
| 1 | 0 | 2 | 2 | 3 fixed, 1 ruled. Fixed: a same-key request racing on an existing item got `Illegal` (replay now re-runs after the row lock); a git killed mid-command left ref locks that failed every later flush (every stale `*.lock` removed at start and before a retry); `verify` ignored identity and `blocked_from` of the row. Ruled: one fetch per queued notification (performance only) |
| 2 | 0 | 0 | 2 | 1 fixed, 1 ruled. Fixed: a detached auto-gc could hold a lock the removal deletes (local git commands now run with `gc`/`maintenance.autoDetach=false`). Ruled: spaces inside SQL literals (cosmetic) |
| 3 | 0 | 1 | 1 | 1 fixed, 1 ruled. Fixed: a flush with nothing to mirror failed on `git add -- _state` (pathspec error) and retried for ever, e.g. on every new project's first start. Ruled: an attached gc orphaned by a cancelled call can lose its lock on a fast restart (rare, own clone only, self-repairing); doc comments narrowed |
| 4 | 0 | 0 | 2 | 2 fixed. A lock-removal error on the retry path ended the sync (a regression of round 1; now logged and retried); the round-1 `blocked_from` test didn't reach the new check (test added) |
| 5 | 0 | 0 | 2 | Nothing worth fixing; the loop stopped. Ruled: `.git` as a file is unsupported (P05 makes a plain clone, R-i/R-o); doc-comment width and a partly redundant check (cosmetic) |

| | |
|---|---|
| Tokens (in / out) | n/a: the controller can't read `/cost`, and the session's usage was gone when Jann came back to it. Subagent totals: reviewers 131k + 114k + 137k + 130k + 115k, fixers 124k + 55k + 81k + 74k tokens |
| Cost (API-equivalent) | n/a, as above |
| Wall time | 29 Nov 2026 ~22:45 to 30 Nov 2026 01:03 (PR #24 merged), about 2 h 20 min, including a stop of about 1 h at the usage limit during the round-1 fix |
| CI green on first push | no: PR #23 failed `gate` (`commit-msg`) and `pr` (branch slug); tests and coverage passed. PR #24, the same tree with reworded commits, passed every check |

Notes: a throwaway PostgreSQL started with `cargo xtask db up` kept disappearing after a few minutes mid-crash-test;
the fix subagents used an existing throwaway container instead. Worth a look at `xtask db`.

## Verdict

- **Would Jann have merged it as is?** yes
- Why: Jann: "Yes I would merge it like that." No further reason given.

## Totals

| Tokens | Cost | Wall time | Jann's time |
|---|---|---|---|
| n/a (only step 1 known: Opus 6.5M cache read + 226.7k cache write / 82.7k out) | n/a (only step 1 known: $4.61); steps 2 and 3 not read from `/cost` | about 11 h 40 min (6 h 48 min + 2 h 30 min + 2 h 20 min), of which 5 h 26 min idle waiting for the spec approval | n/a: not measured |
