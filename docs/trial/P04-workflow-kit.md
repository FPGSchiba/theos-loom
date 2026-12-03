# Trial record: P04 · Workflow kit

Started: 29 Nov 2026, 13:00 · Finished: 1 Dec 2026, about 12:45

## Step 1: Refine

This session's CLI login (work account) can't load plugins outside an allow-list, so no spike
loads the kit here. The design rests on Claude Code's documented plugin behaviour, and the live
test runs after the review (question 2).

Findings of session A1:
- `FPGSchiba/bmad-method` doesn't exist on GitHub yet. Creating it needs Jann's OK.
- Latest stable upstream is `v7.0.0` (29 Nov 2026). `v6.12.x` has no PO, no ticket tree and no
  `tickets.py`, so decision 0020 needs v7.
- v7 ships as Agent Skills (`npx skills add`), not as a Claude Code plugin. P03 loads the kit with
  `--plugin-dir /kit`, so the fork needs a plugin manifest.
- superpowers (MIT) isn't in BMad. P03's `RunSpec` pins one kit (one repo, one version).
- `ac-trace` on `phase/P04-…` needs a test per TU-04 AC in theos-loom.

| | |
|---|---|
| Tokens (in / out) | |
| Cost (API-equivalent) | |
| Wall time | |
| Builder-check questions | 5 · 1 went to Jann (question 9); 4 settled as Claude's calls (R-c, R-k, R-m, R-t) |

Questions to the decider (Jann):

| # | Question | Answer | Decision record |
|---|---|---|---|
| 1 | How are TU-04.4 and TU-04.6 (model behaviour) proven: (a) enforced in code by kit hooks and scripts, tested without a model, or (b) the same plus a live `claude -p` run on a sandbox story as a separate, non-required job? | (b): the code enforcement plus the live test. | 0027 |
| 2 | This session's login can't load the kit as a plugin. Move the refinement to a new session, or run the live test later? | The live test runs after P04's implementation and review. P04 builds it; its first run, in a session or job that can load plugins, comes after the review. A failure becomes a follow-up PR. The refinement stays in this session. | 0027 |
| 3 | How does superpowers get into the kit: copied into the fork at a tag, a second pinned kit, or a git submodule? | Copied into the fork at a tag, with its MIT licence. The tag is configurable: a config file in the fork names it, a script re-copies at that tag, and a check fails when the copy doesn't match it. | 0028 |
| 4 | How is the overlay built: injected at session start per worker role with the upstream text untouched, or as patches to the skill texts? | Injected per role (an environment variable set by Loom), with the copied upstream skills untouched; hooks enforce what matters. Planning sessions without a role are unchanged. | 0029 |
| 5 | Who merges changes to the fork? | The fork's `main` is protected; every fork PR waits for Jann's merge, never auto-merge. Jann: "That is a fine cost." | 0030 |
| 6 | How is `FPGSchiba/bmad-method` created: a standalone repo with upstream as a second remote, or a GitHub fork? | A standalone public repo with upstream history to `v7.0.0` and upstream as a second remote, so no PR can target bmad-code-org by mistake. | 0030 |
| 7 | How does the live test run after the review: a local ignored Rust test through P03's runtime, or a hand-started GitHub Actions workflow? | A local test Jann starts himself; no Claude token goes to GitHub. | 0027 |
| 8 | Where does the kit's checking logic live (hook decisions, end-of-run checks, keys for sliced stories): in Loom's binary behind one-line kit shims, or in Python scripts in the fork? | In Loom's binary (`loom kit hook <event>`); P05's worker image carries `loom`. | 0029 |
| 9 | (builder check) superpowers' skills call each other as `superpowers:<skill>`, but inside the kit they are `loom-kit:<skill>`. Rename the references mechanically in the copy, map them in the overlay, or ship superpowers as a second plugin? | The copy script renames `superpowers:` → `loom-kit:` and nothing else; the check compares with the tag plus that rename. | 0028 |
| 10 | (spec review, raised by Jann) R-l: nothing in code saw whether the implementer skipped the final whole-branch review. Can it present evidence? | Yes: the hook denies a subagent start built from superpowers' final-review template and logs every subagent start; the implementer check reports from the log (R-u). Jann rates the risk low. | 0029 |
| 11 | Approve the phase spec. | Approved (after question 10). | – |
| 12 | Approve the plan, and the creation of `FPGSchiba/bmad-method` on GitHub in Task A1. | Both approved. | 0030 |

## Step 2: Implement

| | |
|---|---|
| Tokens (in / out) | last sitting only: 98 in, 21.0k out, 20.4M cache read, 448.7k cache write (claude-opus-5-5) |
| Cost (API-equivalent) | last sitting only: $8.09 (`/cost`, 45 min wall, 3 min 47 s API). The first two sittings' costs are lost: the session was interrupted and closed before `/cost` was read, so the step's real total is higher. `/usage` showed general-purpose subagents at 23 % of the last 24 h. |
| Wall time | 29 Nov – 1 Dec 2026, three sittings (paused overnight twice; one usage-limit stop) |
| Plan gaps raised | 2 (questions 13 and 14 below); 15 and 16 were approvals of side effects |
| Plan changes allowed | none to the plan text; Jann decided two fork changes the plan did not foresee (13) |

Started 29 Nov 2026, session B. Fork PR: https://github.com/FPGSchiba/bmad-method/pull/1 (waits for
Jann, decision 0030). Companion PR: #21 (`uv` in the gate), merged by Jann during this step.

Questions to the decider (Jann) during implementation:

| # | Question | Answer | Decision record |
|---|---|---|---|
| 13 | The fork's CI runs pre-commit formatters on every file, which would rewrite the verbatim superpowers copy; upstream's `docs/` and `docs-site/` document the six removed skills (about 290 mentions) and the docs build validates links. Exclude `vendor/superpowers/` from pre-commit? What to do with the docs trees? | Exclude `vendor/superpowers/`. Delete `docs/` and `docs-site/` and their CI job; `CHANGELOG.md` stays. | to record (protected path, own PR) |
| 14 | The permission system denied a subagent's edits for 13 as check-weakening. How to apply them? | Claude applies them in its own session, so each permission prompt reaches Jann. | – |
| 15 | The gate's commit-msg check rejected commit messages already pushed (two `docs(trial)` scopes, a 73-character summary, then an upper-case start). Reword and force-push the phase branch? | Yes, each time (three message-only rewords, tree unchanged, `--force-with-lease`, before the PR opened). | – |
| 16 | The full local gate needs uv 0.13.10. Update uv on this machine? | Yes. | – |

Notes:
- The fork's pytest has 14 tests that fail on Windows only (`WinError 1314`, symlinks need a
  privilege); they pass on the fork's `windows-latest` and `ubuntu-latest` CI.
- `main` carried duplicate decision numbers 0027–0030 (P02's and P04's refinements both used them).
  Not fixed here (protected path); for Jann. Question 13 is decision 0032 (PR #26).
- Implementation PR: #27, CI green on its first run. Jann merged the fork PR; `kit-v1.0.0` is
  tagged on its merge commit (770cda6) and the tests pin it (plan Task B14). #27 stays open for the
  review step.
- Every task had a per-task review; 9 of 20 tasks needed one fix round, none more. Running the
  real gate (Linux CI by hand, then the full local gate) found what per-task runs missed: commit
  message rules, `// AC:` tag placement, a Linux-only clippy lint, the `loom` coverage drop and a
  yanked `sha2`. Lesson for the loop: implementers must run `cargo xtask gate` before committing,
  not only crate tests.
- Gate issue for Jann (xtask, protected): in the full local gate, `xtask::db`'s own tests remove the
  gate's PostgreSQL container while the workspace tests still use it, so `test` and `coverage`
  fail locally ("connection refused" in `loom::crash`).

## Step 3: Review

| Round | Critical | Important | Minor | Notes |
|---|---|---|---|---|
| 1 | 0 | 2 | 2 | 3 fixed, 1 ruled. Fixed: key assignment ran over the whole planning copy, so any keyless draft epic blocked every slicer run (scoped to the brief's epic, `--epic`); the slicer's `origin: sliced` check took "new" from `git status`, so it saw nothing once the slicer committed, and the hook's key edits stayed uncommitted (new = added since `merge-base HEAD origin/HEAD`, uncommitted changes fail); the refiner's "verbatim" criterion was a substring match (whole lines now). Ruled: plan-check errors outside the slicer's epic still fail it (the planning repo's own check keeps `main` clean). |
| 2 | 0 | 3 | 0 | 3 fixed: key assignment wrote a second `origin:` line when the slicer had written one (parse error); the slicer check passed silently when the output folder was a subfolder of its clone (must be the root); `slicer.rs` held raw NUL bytes, so git and GitHub showed it as binary and the PR showed none of its code. |
| 3 | 0 | 1 | 1 | 1 fixed, 1 ruled. Fixed: the hook stamped `origin: sliced` on keyless drafts already in the seed (the hook now keys only the stories the slicer added). Ruled: rename detection lets a rewritten story under a similar name count as renamed, not new (`--no-renames` would flag every `git mv`; the decider reviews the slicing PR). |
| 4 | 0 | 1 | 2 | 2 fixed, 1 ruled. Fixed: a regression from round 3 — the check still demanded keys on seed drafts and dropped stories the hook never keys, so such runs could never pass; the hook now checks the clone root before writing anything. Ruled: PreToolUse only checks that `LOOM_BRIEF` is set (an unreadable brief is reported at SessionStart and blocks at Stop). |
| 5 | 0 | 1 | 0 | Fixed in the last wave: the check demanded `origin: sliced` on new dropped stories and on new stories outside the epic, which the hook never stamps. Third variant of one class (directive 3): the hook and the check now share one classification (`slicer_stories`), and a story outside the epic fails with its own message. |
| Targeted | 0 | 0 | 2 | Nothing worth fixing; 2 ruled: the Stop hook reads the planning copy three times (time only); a line break in `assign_only`'s doc comment. |

Process notes: rounds 3–5 found variants of one problem — the slicer's Stop hook and its check
each decided on their own which stories are "the slicer's". Fixing the instance each round let the
next variant through; the last wave fixed the class (one function both use). Lesson for the loop:
when a fix narrows a set in one place, the reviewer brief should ask where else that set is
computed. Fix agents could not run the PostgreSQL tests or the full gate locally (the gate ran 35
minutes and was stopped); CI ran them on every push.

| | |
|---|---|
| Tokens (in / out) | Opus 408 / 114.9k (18.3M cache read, 739.1k cache write); Sonnet 292 / 78.2k (11.8M cache read, 355.0k cache write); Haiku 116.1k / 11.8k (from `/cost`) |
| Cost (API-equivalent) | $12.90 (Opus $10.04, Sonnet $2.85, Haiku $0.02); API time 29 min 56 s |
| Wall time | 53 min 17 s (`/cost`, wall) |
| CI green on first push | yes (every push of the loop green) |

## Live test (decision 0027)

Run by Jann by hand after the merge of #27, on an Ubuntu 24.04 VM (Proxmox) with rootless Podman,
PostgreSQL and a Claude login; the worker model was Sonnet. The refiner case passed on the first
run. The implementer case passed on the sixth, after three decisions and five follow-up PRs:

| Run | Implementer case | What it showed | Follow-up |
|---|---|---|---|
| 1 | fail: dispatch log empty | The temp dir and the test database were gone after the failure, so the cause could not be read. The documented command ran nothing (`kit_live` is the binary, not a test name). | #30: keep the evidence (`events.jsonl`, tool-call list); the command fixed |
| 2 | fail: dispatch log empty | Four `Bash` calls, no subagent. The model saw the overlay and said: "I did both plan tasks myself instead of dispatching a subagent per task, since they were small." The implementer check only reported the counts, so the run ended cleanly. | Decision 0038, #32 (spec), #33 (code): the check fails without a task implementer and a per-task review |
| 3 | fail: two `other` starts | The Stop hook blocked three times; the model ran two self-written reviews after the fact and called rebuilding through subagents "performative". The test's prompt spelled out "implement, commit, push, open a PR". | #35: the prompt names only the role and the story; also the hook now reads its whole stdin before deciding (an EPIPE race CI caught) |
| 4 | fail: eight `other` starts | A subagent per task and a review per task; the model loaded `loom-kit:subagent-driven-development` on its second pass. Its prompts kept the templates' openings and headings but condensed the prose, which the marker lines never match. | Decision 0039, #36 (spec), #37 (code): classify by each template's opening phrase |
| 5 | fail: four `other` starts | No `Skill` call; the controller drafted the code with `Bash`, then wrote its own "You are the task implementer for Task 1…" prompts to verify the draft. Rightly `other`. | Decision 0040, #38 (spec), #39 (code): an implementer's subagent starts are denied until the skill is loaded |
| 6 | **pass** (158 s) | The skill was loaded, the tasks were built and reviewed by template-built subagents, the PR was opened. | – |

On 3 Dec 2026 the refiner case passed again (144 s) with the hook binary of decisions 0038–0040, so
both cases pass on `main`. (Two attempts before it ended early, without a tool call: the five-hour
usage limit, which the runtime reported as `RateLimited`, and an unset login token.)

Findings for P05, not fixed here: the worker container has no git identity (every implementer run
had a failed first commit and set a made-up one); the controller ran `gh pr create` before its
commit existed in two runs (the stub `gh` doesn't care; the real Stop check would).

Lesson for the loop: the per-task and final reviews could not see any of this. Model compliance
only shows in a live run, and each fix to a prompt or a text matcher let the next variant through
(directive 3) until the gate moved to what the hook can observe: whether the skill was loaded.

## Verdict

- **Would Jann have merged it as is?** yes
- Why: "Code looks good to me."

## Totals

| Tokens | Cost | Wall time | Jann's time |
|---|---|---|---|
| n/a: only step 3 has numbers (above); steps 1 and 2 await `/cost` | n/a: step 3 $12.90; steps 1 and 2 not recorded | step 2: 29 Nov – 1 Dec, three sittings; step 3: 53 min | n/a: not measured |
