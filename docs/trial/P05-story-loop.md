# Trial record: P05 · Story loop end to end

Started: 3 Dec 2026 · Refinement finished: 4 Dec 2026

## Step 1: Refine

| | |
|---|---|
| Tokens (in / out) | n/a: the session can't read its own usage, and `/cost` wasn't read before it ended |
| Cost (API-equivalent) | n/a (same reason) |
| Wall time | 3 Dec 2026 afternoon to evening, plus 4 Dec 2026 morning (PR follow-up and plan approval) |
| Builder-check questions | 8 · 0 went to Jann; all settled as Claude's calls (R-b, R-f, R-g, R-j, R-m, R-o, R-q, R-v, R-w) |

Questions to the decider (Jann):

| # | Question | Answer | Decision record |
|---|---|---|---|
| 1 | Who runs the builder check the stand-in's approval depends on: the stand-in its own (A), or the refiner's (B)? Jann asked back what the stand-in is, and why it is built. | Loom never goes live without a decider: no stand-in in production. The stand-in exists only in tests; P05 ships the decider seam, P11 fills it. | 0043 |
| 2 | What must be built before the editor is onboarded? | All 20 phases. Loom is v1.0.0 only after P00–P20 have merged; only then is the editor onboarded. Full functionality, no shortcuts to onboard faster. | 0043 |
| 3 | The live end-to-end run: real GitHub sandbox repos (A) or local remotes with a stub `gh` (B)? | A: two private sandbox repos on GitHub (planning and component), reused by later phases and their end-to-end tests. | 0044 |
| 4 | Does P05 run `ready` backlog stories (no epic), so compliance stories can clear a drift pause (A), or leave them to a later phase (B)? | A. | 0045 |
| 5 | (Jann asked whether Claude agrees with decision 0043; Claude named the cost and proposed:) once P05–P08 and P10–P12 have merged, Loom builds its own remaining phases (P09, P13–P20) as its first component, still before the editor and v1.0.0? | Yes, as proposed. | 0043 |
| 6 | How the loop is driven: a reconciler (A), one task per story (B), or a job queue (C)? | A ("with Rust matches the code should be pretty readable"); P08 adds the scheduling policy, no job queue. | 0046 |
| 7 | What the refiner records about the decider's answers: a "Decisions during refinement" section in every design, checked in code (A), or only the test stand-in's assumptions (B)? | A. Jann added two wishes for the umbrella's "Later": a Linux service installed by a script, and self-update on approval or at configured times. | 0046 |
| 8 | Approve the phase spec (with Claude's calls R-a–R-w after the builder check), and open the protected PR. | Approved ("Sounds good to me"). Protected PR: #44. | – |
| 9 | Approve the plan. | Approved on 4 Dec 2026 ("Yes I approve the plan"). | – |

Side work in this step: #44's `gate` failed on a yanked crate (`pin-project-lite 0.2.18`), unrelated to its
content; fixed in #45 (`Cargo.lock` only, auto-merge). At Jann's request, `main` (with #43) was
merged into #44 first. #45's own gate failed once on the commit scope `deps` (not allowed); reworded
without a scope, it merged on 4 Dec 2026, and #44 merged after it.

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
