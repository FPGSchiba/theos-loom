# Trial record: P06 · Repo contract and audit

Started: 1 Dec 2026, 11:21 WEST · Finished: <date, time>

## Step 1: Refine

| | |
|---|---|
| Tokens (in / out) | From `/cost`: Opus 5.5 258 in + 17.6M cache read + 337.9k cache write / 130.8k out; Haiku 5.5 38.0k in / 2.8k out (2 web searches). The builder-check subagent ran on Opus (110.0k tokens) |
| Cost (API-equivalent) | $8.62 (Opus $8.59, Haiku $0.03) |
| Wall time | 53 min 49 s wall, 1 Dec 2026 from 11:21 WEST, including Jann's answers and the spec PR's conflict fix (API 20 min 30 s). Spec PR #28 merged by Jann |
| Builder-check questions | 4 · 0 went to Jann (settled as rulings R-o, R-p widened, R-s with gitleaks in CI's test jobs via the companion PR, R-v no config file, R-w merge base) |

Refined while P04's implementation was still open and before P05 was refined; Jann named P06
(it depends only on P00 in the umbrella).

Questions to the decider (Jann):

| # | Question | Answer | Decision record |
|---|---|---|---|
| 1 | The App (P07), run records (P05), a component pause and a story PR opener don't exist yet. Build only the logic behind narrow interfaces with fakes (A), build the real pieces too (B), or wait for P05 (C)? | A. Jann is also willing to create the GitHub App now, and suggests a new state for pausing a component, built here. | 0033, 0034 |
| 2 | Jann offered to create the GitHub App now: build the real poster (octocrab App auth; the App's token also reads branch protection for the audit) with a by-hand live test on a sandbox repo, or keep it fake-only until P07? | Build the real poster and the live test now. The finished implementation must give Jann clear instructions for setting up the App. | 0033 |
| 3 | How does a paused component start again: a pause carries its cause and a drift pause clears itself when an audit passes (after the fix merges, and nightly), or Jann resumes every drift pause by hand? | Clears itself when an audit passes. | 0034 |
| 4 | A drift pause blocks everything except the compliance story (`origin: compliance`); settings drift only Jann can fix, so its story stays out of the worker queue. Right? | Fine for now. Jann wants automatic repair later and asks to store that idea, and asks whether Loom may push compliance stories directly. | 0034, 0035 |
| 5 | Loom pushes compliance stories straight to the planning repo (new file in `backlog/`, `loom: ready`, `origin: compliance`; settings drift as a draft), automatic repair goes to umbrella §11: build the push now or later? | Now (recommended: it reuses P02's `_state/` push; TU-06.4 needs a story either way). | 0035 |
| 6 | R6 no weakening: general rules for every repo plus language rules for Rust and TypeScript only? | Rust and TypeScript for now and for most projects, but the rules should be configurable, since Loom is open source and should work for other projects. | 0036 |
| 7 | Weakening rules as data in ast-grep rules (rejected: a repo-declared command, hard-coded modules)? After research Jann asked for: ast-grep's own YAML format as ratchets (no more / no fewer), thresholds as file + JSON Pointer + direction, and a PR with fewer tests passes only with Jann's approval? | Yes to ast-grep; asked for research into an existing format; then "Yes very good" to the researched format and the approval escape. | 0036 |
| 8 | Approach: read repos with git (a clone per component; the GitHub API only for settings, PR text, check runs and posting) (A) or the GitHub API only (B)? Plus the calls R-a to R-h (rule modules, `.loom` formats kept, xtask unchanged, theos-loom fails R3 until P07, R4 "no story" for Jann's PRs, `loom contract` CLI, audit nightly and after a merge to a drift-paused component, contract document and umbrella edits in the protected spec PR). | A; all calls accepted. | 0037 |
| 9 | Approve the phase spec and `docs/repo-contract.md` (four builder-check questions settled as rulings R-o, R-p, R-s, R-v, R-w)? | Yes. | – |
| 10 | Approve the plan (14 tasks; Task 1 is a separate gate PR for theos-loom's `.loom/` files and gitleaks in the test jobs; the spec, contract document, decisions and umbrella edits go in their own spec PR, because `docs/` is protected)? | Yes ("Plan sounds good"). | – |

## Step 2: Implement

| | |
|---|---|
| Tokens (in / out) | |
| Cost (API-equivalent) | |
| Wall time | |
| Plan gaps raised | |
| Plan changes allowed | |

## Step 3: Review

| Round | Critical | Important | Minor | Notes |
|---|---|---|---|---|
| 1 | | | | |

| | |
|---|---|
| Tokens (in / out) | |
| Cost (API-equivalent) | |
| Wall time | |
| CI green on first push | yes / no |

## Verdict

- **Would Jann have merged it as is?** yes / with changes / no
- Why:

## Totals

| Tokens | Cost | Wall time | Jann's time |
|---|---|---|---|
| | | | |
