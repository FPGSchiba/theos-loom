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
| 10 | (Jann's note, 9 Dec 2026) The decider should coordinate Loom's workers, renumber, and adjust the architecture spine. Which sessions, which rule, and where? | Loom's own workers. The decider prepares and approves spine changes, tightening and widening, under nine ordered quality points (Jann named generalizability and "no workaround"), fresh reviewers by an autonomy table (hard to undo: decider + 2 reviewers), never-cross lines; renumbering and coordination need no Jann. A new phase P21. Protected PR #46. | 0047 |
| 11 | "Don't reinvent the wheel" for every worker: where? | A principle of the kit, folded into P05 (kit 1.1.0 text and the refiner check): a plan change Jann allowed. | 0048 |

Side work in this step: #44's `gate` failed on a yanked crate (`pin-project-lite 0.2.18`), unrelated to its
content; fixed in #45 (`Cargo.lock` only, auto-merge). At Jann's request, `main` (with #43) was
merged into #44 first. #45's own gate failed once on the commit scope `deps` (not allowed); reworded
without a scope, it merged on 4 Dec 2026, and #44 merged after it.

## Step 2: Implement

| | |
|---|---|
| Tokens (in / out) | Partial: `/cost` of the session's last process only (22 Dec, 2 h 59 min wall): Opus 5.5 264 in / 55.5k out (58.7M cache read, 605.9k cache write); Sonnet 5.5 610 in / 226.3k out (47.6M cache read, 1.1M cache write); Haiku 5.5 232.3k in / 25.6k out. The earlier parts (4, 9, 10, 21 Dec) ran in processes whose usage wasn't read: n/a |
| Cost (API-equivalent) | Partial: $27.58 for the last process (Opus $17.69, Sonnet $9.84, Haiku $0.05); earlier parts n/a (not read before those processes ended) |
| Wall time | 4 Dec, 9–10 Dec, 21–22 Dec 2026 (paused twice at Jann's request, once by the weekly usage limit) |
| Plan gaps raised | the order of B2 and B7 (B2's stand-in needs B7's `latest_builder_check`, Ruling 1); B12 was too large for one task and was split into B12a and B12b (Ruling 3); decision 0048 was folded in during implementation (tasks A2 and B7b added); the CI time limit of the `test` job (gate PR #48). Rulings 1–14 are in the SDD ledger and the PR |
| Plan changes allowed | Decision 0048 (What exists), folded in by the refinement session on 9 Dec 2026. Implementation question: kit 1.1.0 was already merged and tagged, so which version carries 0048's text? Jann: 1.2.0 (9 Dec 2026). |

Fork PRs: #2 (kit 1.1.0), #3 (kit 1.2.0), both merged by Jann; gate PR #48 merged by Jann. The tests pin `kit-v1.2.0`.

## Step 3: Review

| Round | Critical | Important | Minor | Notes |
|---|---|---|---|---|
| 1 | 0 | 11 | 11 | Five fresh reviewers in parallel (four by crate, one on the spec and the ACs); the diff (~25k lines) is too large for one context. Fixed 17 in one fix wave: one step per item per pass (an escalation never blocked and the loop spun; a refused backlog story was refined); `gh` never in a clone, `--repo`, a cleared environment, the planning token for the planning repo (§3.2); untrusted logs read only from regular files, capped; a rate limit holds every start, and an unknown reset waits a poll; `ended_at` from the database's clock; an epic's content is its stories' paths, and its own slicing merge is marked seen; zero config values refused; a run's end stored before the verdict; one escalation predicate; the TU-05.5 planning files stored in the run record and asserted from it; AC tags retagged; README lines; TU-05.4 end to end with a failed attempt's PR; blocked-epic moves; whole poller clones. **Class, directive 3:** six findings of host-side `git`/`gh`/reads on the worker's clone → decision 0058 (PR #53), a capture container; its `git` half needs a spec and plan addition, then implementation. Ruled: one reviewer split into five (diff size); the live test leaves the `review` epic and the TU-05.4 failure injection to the fake loop; Git LFS filters blanked for Loom's own commits (moot under 0058); ~15 deferred minors from the SDD ledger (no behaviour change, or covered by fixes) |
| 2 | 1 | 16 | 16 | 26 Dec 2026, after the addendum (diff ~41k lines): six fresh reviewers in parallel (four by crate, one on the 0058 trust boundary, one on the spec and the ACs). **0058 holds:** no way found for a worker to run code on the host (read, not run). Fixed 28 items in one fix wave, grouped by cause. *Critical:* a story without its own `loom` key in a ready epic counted as paused, so stories Loom sliced were queued and never run (missed in round 1; the fixtures carried their own mark). *The reconciler acted on old state:* a poll older than the slicing merge (a second intake), stories queued in one pass only, steps repeated on facts older than the last step, an earlier slicing's PR or branch taken for the new one (endless paid slicer runs); new tests drive `Reconciler::run`, not only single passes. *Loom's own faults cost finished work:* a GitHub error in the verdict counted as the run's failure (made worse by round 1's F9), a failed capture after a push blocked without its retry, block notes without the cause, finishes that failed for ever. *The verdict:* `pr.base` unchecked, R8 against a stale `main`. *A worker could stall Loom:* a closed folder in the capture stopped every later start, the decider socket was unbounded, some git ran uncapped, links in pushes. *Deployment:* runs cloned private repos without a token, the state sync committed every 10 s (TU-02.3: a minute). Plus labels, README lines, leftovers. The controller's check of the wave found one unsafe fix, caused by its own brief: a commit a person pushed to the story branch around a failing run would have been overwritten; now only commits whose `Loom-Run` trailer names a run of the story may be dropped. Ruled: six reviewers for one (diff size); 5 interrupted runs in a row of one step block the item (an addition to R-e, against unattended spend); a finish that fails with the same text for an hour blocks its item; inspection repositories are never `gc`ed (P19); a rate limit without a reset time can hide an earlier one (P08, only with parallel runs); a very long output line of a worker is held in memory (P03 code, its own fix PR); a cut dispatch log is judged on its first part, a NUL in a forged model name keeps a run open until a restart, the tag scan has no overall time limit (all rare) |
| 3 | 1 | 13 | 19 | 27 Dec 2026 (diff ~44k lines): six fresh reviewers by flow, not by crate (an epic's, a story's and a run's life; the trust boundary; Loom as a server; round 2's fixes with the ACs). The six ACs are proven as written; again no way found for a worker to run code on the host. Fixed 18 items in one fix wave. *Critical:* two slicings from the same tree handed out the same story keys, and the poller then left out every story with a shared key, also ones being built; now one slicing at a time and a check of the merge result. *Slicing:* judged by plan errors that were there before, sliced again after Jann had merged it, a second intake after a merge commit, a story un-dropped after `done`, a paused epic's merge. *A worker could stop Loom for good:* a folder nested 30,000 deep aborted the server on every start; one pushed tag stopped every new run of a component. *Deployment:* `gh pr edit` fails with Debian trixie's gh 2.46 (from its issue tracker), the audit read private repositories without a token, `gh` calls had no time limit, the live test could pass only once and its README command selected no test. Plus an escalation lost in a crash, reads of the planning clone during a poll, texts. **Class, directive 3:** Loom's own faults counted as the worker's failure, in all three rounds and twice through a fix for another case → decision 0060 (PR #56), Part D. Also: CI's coverage job failed once on the fake `gh`'s mixed log lines (fixed), GitGuardian flagged a made-up test token (marked by Jann). Rulings of all rounds: in the plan, after Part D |

| | |
|---|---|
| Tokens (in / out) | Process 1 (23 Dec 2026, round 1 and its fix wave, decision 0058): Opus 5.5 934 in / 308.8k out (92.7M cache read, 1.4M cache write); Haiku 5.5 199.0k in / 19.4k out. Process 2 (26 and 27 Dec 2026, rounds 2 and 3 with their fix waves, decision 0060, Part D into the plan): Opus 5.6 6.7k in / 798.0k out (212.1M cache read, 9.1M cache write); Haiku 5.5 664.8k in / 63.4k out |
| Cost (API-equivalent) | Process 1: $32.20 (Opus $32.17, Haiku $0.03). Process 2: $107.34 (Opus $107.23, Haiku $0.11). Rounds 1 to 3 together: $139.54 |
| Wall time | Process 1: 1 h 18 min (API 49 min), 23 Dec 2026. Process 2: 21 h 5 min (API 1 h 57 min), mostly waiting and a night; it includes side work for Jann (cleaning up a full drive) |
| CI green on first push | no: after round 1's fixes, `coverage` failed (the instrumented fake `gh` saw its own `__LLVM_PROFILE_RT_*` variable; fixed in the fake's recorder) and `commit-msg` failed on three fix commits whose summary started upper-case. The fix subagent had reported `commit-msg` as passing; it was not. With Jann's approval (23 Dec 2026) the three messages were reworded (`filter-branch --msg-filter`, trees identical) and pushed with `--force-with-lease` |

### Addendum (decision 0058): refine, 23 Dec 2026

Spec §10 and plan Part C (C1–C9) written from a code map of every host-side git on a worker's
clone. Builder check: 3 questions, 0 to Jann (the guard vs the setup before the start → two
types; the CI capture image → a pinned Debian image with git, R-ad; `HEAD` vs the story branch →
R-ae). Jann asked for research against existing practice (decision 0048 had been skipped): a
research pass with web sources found 12 holes, fixed as H1–H12 in §10.10 (bundle opened as a
path, fsck by git version, parent symlinks, unrestricted Loom pushes, resource bombs, loose
refspec, guard gaps, Podman defaults, worker claims in approvals, in-sandbox checks, the slicer's
`add -A`, the private-repo push). A missing credential helper for the worker's own push was found
while answering Jann.

| # | Question | Answer | Decision record |
|---|---|---|---|
| A2 | Approve the addendum (spec §10 with §10.10, plan Part C). | Approved ("Yes please"). | – |
| A1 | The worker's long-lived token outlives its verdict: limit it on GitHub now (A: `--match-head-commit`, an R3 ruleset; per-run credentials later), or per-run tokens from a worker App now (B)? | A ("Sounds enough for now"). PR #54. | 0059 |

Usage of this refine step (one process, `/cost`): $13.27 API-equivalent; claude-opus-5-5 262 in,
113.2k out, 26.6M cache read, 832.4k cache write ($13.21); claude-haiku-5-5 182.7k in, 15.6k out,
3 web searches ($0.0561); 22 min 24 s API, 1 h 12 min 54 s wall. The same process also ran, before
this step, the P05 refinement follow-ups of 3–22 Dec (PRs #44–#47, #46's test fix, the P07/P10
answers), whose earlier processes weren't recorded.

### Addendum (decision 0058): implement, 23–26 Dec 2026

Plan Part C through subagent-driven development on PR #50. Done and reviewed: C1 (`loom kit
capture`), C2 (the capture sandbox, `UnstartedClone`/`WorkerClone`), C3 (the inspection
repository), C4 (role checks on a `RepoView`). C5 (approvals bound to content) was stopped mid-task
at the end of the day; C6–C9 open. Side work: spec PR #55 (§10 to `main`); the local Linux test
image moved to git 2.53 from `trixie-backports` (spec H2 needs ≥ 2.48; trixie ships 2.47).

Usage, process 1 (`/cost`, 23 Dec 2026, 3 h 16 min wall, 1 h 17 min API): $47.16 API-equivalent;
claude-opus-5-5 728 in, 293.7k out, 99.0M cache read, 2.3M cache write ($39.57);
claude-sonnet-5-5 426 in, 211.6k out, 34.2M cache read, 792.2k cache write ($7.52);
claude-haiku-5-5 351.7k in, 42.7k out ($0.08).

Done on 26 Dec 2026: C5–C9 complete and reviewed (C5 approvals bound to content; C6 the verdict
on captured data; C7 pushes and slicing from the inspection repository, with tree-bomb and
per-commit fixes; C8 the guard, a syn-based source check, `clone_git` removed; C9 the hostile-clone
test, 28 traps proven live and none firing on the host). PR #50 at 3145b1d, all checks green.

Usage, process 2 (`/cost`, 26 Dec 2026, 6 h 48 min wall, 2 h 16 min API): $92.29 API-equivalent;
claude-opus-5-5 1.5k in, 543.3k out, 220.5M cache read, 4.7M cache write ($83.47);
claude-sonnet-5-5 474 in, 157.8k out, 46.1M cache read, 982.7k cache write ($8.64);
claude-haiku-5-5 729.0k in, 81.3k out ($0.17). The addendum's implementation in total:
$139.45 (processes 1 and 2).

### Addendum 2 (decision 0060): refine, 27 Dec 2026

Spec §11 and plan Part D (D1–D9) written from the code of the runner, the driver, the reconciler and
the records. The CLI docs were checked for how an outage is reported. Builder check: 7 questions, 0 to
Jann, all settled in §11 (the CLI's own `<synthetic>` message; a failed verdict that is Loom's fault;
a pull request Jann merged before the verdict; which step ends a hold; asking the decider before a paid
run; an interrupted run that can't be captured; what counts towards the growing wait). Cases found
beyond round 3's: an interrupted implementer's unpushed commits were lost, the sweep at a start deleted
finished runs, a missing price counted as the worker's failure.

| # | Question | Answer | Decision record |
|---|---|---|---|
| B1 | Is an Anthropic outage Loom's fault too (A), or the worker's as today (B)? | A ("A sounds better"). | 0061 |
| B2 | Where does Jann see that Loom is paused before the UI: `loom status` and a file in the planning repo (A), only `loom status` (B), or A with push notifications now (C)? | B: the UI will come fast enough. | 0061 |
| B3 | How: every stage of a run recorded and tried again on its own (1), or the driver retries inside the run's task (2)? | 1. No migration of stored data: Loom is not in use. | 0061 |
| B4 | Approve the addendum: spec §11 and plan Part D. | Approved: the spec by merging PR #57, the plan ("Yes"), both on 27 Dec 2026. | – |

Usage of this refine step (one process, `/cost`, 27 Dec 2026, 25 min 5 s wall, 12 min 58 s API): $6.58
API-equivalent; claude-opus-5-6 78 in, 78.0k out, 6.9M cache read, 504.9k cache write ($6.50);
claude-haiku-5-5 279.9k in, 23.0k out, 254.1k cache read, 106.7k cache write ($0.0796).

### Addendum 2 (decision 0060): implement

Usage, process 1 (`/cost`, 27 Dec 2026, 1 h 22 min 42 s wall, 41 s API): $1.65 API-equivalent;
claude-opus-5-6 26 in, 4.6k out, 839.7k cache read, 173.8k cache write ($1.65);
claude-haiku-5-5 1.2k in, 15 out ($0.0001). No task started: the process waited for round 3's fixes
and read the plan.

Process 2 (1 Jan 2027, start to about 20:05): D1–D4 built, each reviewed by a fresh subagent, CI green at
9fd7a7e; D5 begun, nothing committed. Usage n/a: the PC crashed, and `/cost` was lost with the process.

| Task | Commits | Review |
|---|---|---|
| D1 faults, outages | 07da832, e72bc15 | 1 fix round: the CLI's own message was priced, so an outage ended as `NoPrice` |
| D2 the runner's faults, the mirror | d0397e2, 71ec112, 7769f0a | 1 fix round: 4 Important (places and the cap before the start), 7 minor; CI red on d0397e2 (misplaced AC tags, one Podman test with the old rule) |
| D3 stages, holds, last pass | d35b939 | clean, 7 minor deferred |
| D4 the rules of the holds | 3acf2be, 9fd7a7e | 1 fix round: a repaired place stayed held behind a broken one; a running run kept stale holds |

Question to Jann: reword the pushed commit f320fad (upper-case summary, refused by `commit-msg`) and push with
`--force-with-lease`? Answer: yes, this once (now 7769f0a, same tree). Plan gaps found by the conflict
scan and ruled: 7 (D-a to D-g), 6 more on the way (D-h to D-m); they go into the PR with Part D.

Usage, process 3 (`/cost`, 1 Jan 2027, 30 min 19 s wall, 43 s API): $2.46 API-equivalent;
claude-opus-5-6 6 in, 5.6k out, 641.9k cache read, 277.1k cache write ($2.46). After the crash: its
cause looked into, the state saved; no task worked on.

## Verdict

- **Would Jann have merged it as is?** yes / with changes / no
- Why:

## Totals

| Tokens | Cost | Wall time | Jann's time |
|---|---|---|---|
| | | | |
