# Trial record: P07 · Merge pipeline and review check

Started: 21 Dec 2026 · Finished: <date, time> (refinement done 22 Dec 2026; spec PR #49 waits for Jann)

## Step 1: Refine

| | |
|---|---|
| Tokens (in / out) | From `/cost`: Opus 5.5 326 in + 30.2M cache read + 613.6k cache write / 134.6k out; Haiku 5.5 454.6k in / 53.7k out (15 web searches). Includes the subagents: the architecture review, the builder check, two research runs (fast checks, Theos Rust practices) |
| Cost (API-equivalent) | $13.00 (Opus $12.77, Haiku $0.22) |
| Wall time | 1 h 29 min 25 s wall over 21–22 Dec 2026, including Jann's answers, the exchange with P05's sessions and the spec PR's CI fix (API 24 min 38 s) |
| Builder-check questions | 8 · 2 went to Jann (non-story PRs, exact revert); the rest settled as rulings R-w, R-x, R-y, R-z, R-aa; push CI on the default branch was already required by the contract's R2 |

Questions to the decider (Jann):

| # | Question | Answer | Decision record |
|---|---|---|---|
| 1 | TU-00.4: switch theos-loom's own label `approval` to `loom-approval` now (Jann runs `loom approve`, the App posts it; `loom-review` and `loom-contract` stay off theos-loom until stage 2), or leave the label gate until Loom onboards itself? | Switch now, as recommended. Jann adds: the component that watches GitHub matters most; Loom needs a general way to hook into GitHub. | 0053 |
| 2 | What should the GitHub hook serve beyond the merge pipeline, and what bothers you today? | A general layer per integrated service, so nothing is rebuilt inside the project; asks for an internal event bus fed with all GitHub events, later also Claude subscription events and finished runs. | 0050 |
| 3 | Bus storage: in-memory (A), durable PostgreSQL log with per-consumer cursors (B, recommended), external broker (C)? | Asked why not memory only and what storage gives; then why anything needs waking when Loom is one binary. Settled on: a durable log in PostgreSQL, an in-process signal after each append, `NOTIFY` only for writes from the CLI, a cursor per consumer; facts stay level-based. Jann: "Yes"; asked for a short architecture with a subagent review. | 0050 |
| 4 | After the architecture review (REST not GraphQL per T5, merges read from the default branch's history, the reconciler stays the only decider, at-least-once delivery): the App needs Actions read for job logs; and should the GitHub layer be a new crate `loom-github` (T1 edit, protected) or a module of the `loom` binary? | Jann adds the Actions read permission. A separate crate: "the cleaner pattern"; one integration crate per service. | 0050 |
| 5 | A fix for a failure `main` shares (TU-07.6), or R11's fix: a bug story Loom pushes to the component's `backlog/` (`origin: main-fix`, `ready`, the normal loop and gate) (A), or a direct fix run without a story (B)? R11's revert is mechanical (`git revert` by the service) and skips the review loop either way. | A. | 0051 |
| 6 | The review queue's risk score (TU-07.5): sensitive paths listed as data in `component.toml` and a score computed in code from size, sensitive and protected paths, review cap hit with open findings, and fix rounds (A), or a model's rating per merge (B)? | A. | 0052 |
| 7 | Follow-up to 1, found while writing: once theos-loom requires `loom-approval`, every ordinary PR needs the App's post, and nothing may hold the key today (no server before P11, never in CI, not on Jann's PC where Claude's sessions run). Build everything in P07 and switch theos-loom when Loom's server runs its repo in stage 2 (A), or run an approvals-only watcher on the home server now (B)? | A (changes answer 1: theos-loom keeps the label `approval` until stage 2). | 0053 |
| 8 | Builder check: who posts `loom-review` on PRs that aren't a story's (Jann's own, or his hand sessions')? Passed at once (A), the review loop too, reporting findings only, no fix runs on his branch (B), or `loom approve` (C)? | B. | 0054 |
| 9 | Builder check: R11's revert of a merge that added tests deletes them, and R6 fails that without approval. Accept the wait for `loom approve` (A), or a narrow R6 exception for a PR that is exactly the inverse of one default-branch commit, checked in code, a contract change (B)? | B. | 0055 |
| 10 | Passed on by P05's implementation session at Jann's request: workers can't run Loom's own checks (PostgreSQL, Podman) in their container, so CI becomes the inner loop. Put "checks inside the worker" into P07 (A), P08 (B), or a phase of its own, P22, in stage 1 after P07 (C, recommended)? | C, as long as P22 and P08 can run in parallel (they can: P07 → P08 ∥ P22 → P10). P22's draft ACs TU-22.1–22.5 brought for approval with the spec. | 0056 |
| 11 | P22's goal and time targets: goal "fast checks, CI runs last and only confirms"; TU-22.6 same verdict locally and in CI (mismatch recorded, an R2 finding); TU-22.7 per-check `budget` in `.loom/checks.toml`, flagged not failed; TU-22.8 ≥ 90 % of story PRs green on first CI push? Plus a shared build cache across worker runs. | Yes. Jann asks for research on speeding up Rust testing and GitHub Actions, and a stage-2 phase that speeds checks up further. | 0056, 0057 |
| 12 | After the research (baseline 4.7–9.5 min CI, 70 % green on first push): P22 gains TU-22.9 (warm build state per toolchain and lockfile); P23 "Faster checks" in stage 2 (TU-23.1–23.4); slow tests: TU-22.10 (fast and `slow_` tiers, affected-only, theos-editor's rule), TU-22.11 (a fast test over its limit fails), a test-writing guideline in the kit; approve P22, P23 and the P07 spec? | Approved. Jann asks for research into Rust best practices specific to Theos. | 0056, 0057 |
| 13 | After the Theos research: P22 gains TU-22.12 (retry-passes and leaked processes fail) and TU-22.13 (R6: assertion-free tests, changed goldens and snapshots, deleted proptest regressions need approval); and approve the P07 plan (25 tasks; Task 1 checks P05's interfaces on `main`)? | Both ACs approved; plan approved. | 0056 |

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
