# Trial record: P06 · Repo contract and audit

Started: 1 Dec 2026, 11:21 WEST · Finished: 4 Dec 2026 (review done, waiting for Jann's merge)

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
| Tokens (in / out) | n/a: Claude can't read `/cost`; Jann fills it in from the session's `/cost` |
| Cost (API-equivalent) | n/a: as above |
| Wall time | About 5 h 50 min, 1 Dec 2026 from 12:15 to 18:05 WEST, including a pause for the weekly usage limit (the Task 10 implementer stopped until the limit reset) and Jann's two answers |
| Plan gaps raised | 2, both at plan risk 2 (Task 10, `cargo deny`): first `octocrab`'s `rsa` 0.9 (RUSTSEC-2023-0071), then, after the advisory database changed, `chrono` unmaintained, `crypto-bigint` and `curve25519-dalek` in its tree |
| Plan changes allowed | 1: drop `octocrab`; the App client is built on `reqwest` and `jsonwebtoken` 9 on `ring` (decision 0043, PR #34). The first answer (ignore the advisory, PR #31) was replaced by it and #31 closed |

Implementation ran with superpowers:subagent-driven-development: 14 tasks, an implementer and a
task reviewer per task (Sonnet for most, Opus for Tasks 6, 9, 10 and 13 and their reviews), and
fix rounds on Tasks 5, 9, 10 and 13. Two task reviews found Important issues that would have
shipped: the App client counted hidden ruleset bypass actors as none and ignored classic
protection without `enforce_admins` beside a ruleset (R3 failing open), and the after-merge poll
used a shared clone's head as "last audited". Task 1 is the gate PR #29 (`.loom/` files and
gitleaks in the test jobs), waiting for Jann.

Questions to the decider (Jann) during implementation:

| # | Question | Answer | Decision record |
|---|---|---|---|
| 11 | `octocrab` pulls `rsa` 0.9 with RUSTSEC-2023-0071 and `cargo deny` fails (plan risk 2): ignore the advisory, allow `aws-lc-rs` for JWTs, or an own signer on `ring`? | Ignore the advisory (recommended). | replaced by 0043 |
| 12 | The advisory database now also flags `chrono` (unmaintained), `crypto-bigint` and `curve25519-dalek` in `octocrab`'s tree: drop `octocrab` for `reqwest` + `jsonwebtoken` 9, ignore all four, or keep `octocrab` with an own signer? | Drop `octocrab` (recommended). | 0043 |

## Step 3: Review

| Round | Critical | Important | Minor | Notes |
|---|---|---|---|---|
| 1 | 0 | 4 | 3 | Fixed 6: R10 skipped `export-ignore` paths; contract R8 failed merge commits (decision 0041); R5 checked one sample per required glob; check summary uncapped; `loom audit --plan` passed R4 without a store; protection tests tagged TU-06.3. Ruled 1: per-file git spawns in whole-tree scans — performance only — cost: slow audits of very large repos. Added from P05's questions: `RunRecord { story, runs: Vec<RunId> }` (decision 0042) |
| 2 | 0 | 1 | 3 | Fixed 4: nightly audit took "could not judge" (gitleaks missing, git errors) as drift; reused clone ignored a changed origin URL and no-plan clone folders could collide; R10 export overwrote case-clashing paths; a passed story whose push wasn't recorded stayed `loom: ready`. Fixer's ruling: a passed story never found in git is settled for good — flush fetches main first — cost: it stays `loom: ready` as before |
| 3 | 0 | 1 | 2 | Fixed 3: gitleaks fatal errors were reported as a missing report file (now `--exit-code 99`); one unjudged rule skipped pausing for judged drift in other rules (judged failures now pause even with another rule unjudged); an unjudged drift-paused component was fully re-audited every poll (the unjudged head is recorded, so the paused poll skips it). Also: coverage tests added for `loom` and `loom-store`; the App client's decision references changed from 0039 to 0043 |
| 4 | 0 | 1 | 2 | Fixed 1: the per-rule unjudged flag swallowed judged violations of the same rule; the model was changed per directive 3, so violations and errors are kept apart per reason. Ruled 2: a broken repo `.gitleaks.toml` stays unjudged — the file is protected and the nightly error shows gitleaks' message — cost: no story for it; a test name over-promises logging — no behaviour change |
| 5 | 0 | 1 | 4 | Fixed 4: the drift pause lost a cause that was temporarily unjudged; R4 dropped its violations on a read error; errors were printed like violations; `blob_at_head` swallowed git failures. Ruled 1: `RuleResult` can be built inconsistently from outside — nothing does it, no behaviour change |

The session stopped on 3 Dec 2026 and resumed on 4 Dec. The local crash test (`loom::crash`) fails
under full parallel load on Windows with database EOF errors, and passes alone and in CI: the
environment, not the code. The yanked `pin-project-lite` was fixed on `main` (#45). The PR touches
`docs/plans` and `docs/trial`, which are protected, so it waits for Jann: no auto-merge.

| | |
|---|---|
| Tokens (in / out) | From `/cost` (subagents included): Opus 5.5 780 in + 50.3M cache read + 1.3M cache write / 207.4k out; Haiku 5.5 162.8k in / 12.9k out |
| Cost (API-equivalent) | $21.98 (Opus $21.95, Haiku $0.02) |
| Wall time | 5 h 48 min 46 s of session wall time (API 34 min 20 s), over 3 Dec 2026 from 20:40 WEST and 4 Dec. It includes the overnight stop, a wait for the usage limit, answering P05's eight questions, docs PR #43 and resolving PR #34's conflicts |
| CI green on first push | no. The first push failed `commit-msg` (two round 1 subjects, reworded with Jann's leave) and `test`/`coverage` (no gitleaks in CI until #29); then `coverage` failed (P06 lowered `loom` and `loom-store` by more than 1 point). Green from round 3 on |

Final review: 5 rounds, then the last fix wave and a targeted review that found nothing worth
fixing (decision 0008). In total 0 Critical, 5 Important, 14 Minor; 18 fixed, 4 ruled by the review
(the fixers ruled a few more), plus decision 0042's change. Decisions from Jann in this step: 0041
(R8 skips merge commits), 0042 (R8 accepts every run of the story), and leave to force-push the
reworded commits.

## Verdict

- **Would Jann have merged it as is?** yes
- Why: Jann: "yes I would merge it like that", after the five review rounds and with CI green on
  the final head (`49a6c50`).

## Totals

| Tokens | Cost | Wall time | Jann's time |
|---|---|---|---|
| Refine: Opus 17.9M in (cache incl.) / 130.8k out; implement: n/a; review: Opus 51.6M in (cache incl.) / 207.4k out, Haiku 175.7k | $30.60 known (refine $8.62 + review $21.98); implementation n/a, never read from `/cost` | about 12 h 32 min (refine 54 min, implement about 5 h 50 min, review 5 h 49 min) | n/a: not measured; ten refinement answers, two during implementation, five during review (0041, 0042, P05's Q1 and Q2 together, the force-push, the verdict) |
