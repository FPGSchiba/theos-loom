# P07 · Merge pipeline and review check — phase spec

Status: approved by Jann (decider approval, trial step 1) · 22 Dec 2026
Source: `docs/specs/00-umbrella.md` §9 P07, with §3.1 steps 8–9 (gate, review queue), §3.2 (who
writes what), §6.1–§6.2 (R3, R5, R11), §7 item 3 (review queue), T4, T4a, T5, T6, T11, read at
umbrella **version 12**. Scope and acceptance criteria come from there; this spec decides how.

**Built on P05's approved spec and its code as it stood on 22 Dec 2026.** P05
(`docs/specs/phases/P05-story-loop.md` on `phase/P05-story-loop`) has not merged. P07 builds on the
interfaces of its §7, adapted to its code where the two differ (§5.4). The plan's first task
checks them against `main` before anything else (§3, Order).

## 1. Goal

After P07, a story's PR goes from open to merged without anyone touching it, and nothing reaches the
default branch unchecked:

- a **GitHub layer** (`loom-github`) is the one place Loom reads and writes GitHub. Its **watcher**
  polls every watched repo and keeps snapshots of PRs and of the default branch's history;
- an **event bus**, a durable log in PostgreSQL with an in-process doorbell, carries what happened
  (GitHub, runs, the Claude CLI, state moves) to whoever reads it. The reconciler stays the only
  part that decides (decision 0046);
- a red PR gets a **fix run** with the failing log. A failure the default branch shares gets one
  **main-fix story** instead, and the affected PRs wait without paying for it;
- a green PR gets the **review loop**: fresh reviewer runs, every finding judged by the decider,
  fix runs, at most 5 rounds plus one last fix and a targeted review;
- the App posts **`loom-review`**, **`loom-contract`** and **`loom-approval`**. Branch protection
  pins them to the App;
- a PR without protected paths **auto-merges** on green. One with protected paths gets `needs-jann`
  and waits for `loom approve`;
- a default branch that turns red after a merge triggers **R11**: pause, revert (or a main-fix
  story), and a push to Jann;
- every merge enters the **review queue** with a risk score.

Production still has no decider until P11 (decision 0043). P07 widens the `Decider` interface;
its tests use P05's test stand-in, widened the same way.

## 2. Acceptance criteria (verbatim from the umbrella)

**TU-07 Safe merge**
- TU-07.1 After CI is green, a fresh reviewer run reviews the PR against the story, the
  directives and the vision. Every finding is judged: it goes to the worker to fix, or it is
  ruled not worth fixing, with the reason. The loop repeats with a new reviewer until one reports
  nothing worth fixing. After 5 rounds, one last fix and a targeted review end the loop as best
  effort, and the PR lists its open findings.
- TU-07.2 Only the Loom GitHub App posts `loom-review`, `loom-contract` and `loom-approval`.
  Branch protection requires them from the App. A check or status with the same name posted with
  a worker's token doesn't satisfy the requirement (verified against a sandbox repo).
- TU-07.3 A PR without protected paths is enabled for auto-merge and merges on green. A PR with
  protected paths gets `needs-jann` and waits.
- TU-07.4 A red default branch after a merge triggers R11 within one poll interval.
- TU-07.5 Every merge is added to the review queue with its risk score.
- TU-07.6 A PR whose checks fail gets a fix run with the failing check's log, and its review loop
  starts only once CI is green. A check that fails the same way on the default branch is not the
  PR's: Loom opens one fix for the default branch, holds the affected PRs without counting it
  against them, and reruns their checks after the fix merges.

**Reading of the criteria** (decided with Jann or forced by the facts; never a change to them):
- *"After CI is green"*: every required check of the PR's head that isn't one of Loom's own three
  has concluded `success` (or `neutral`/`skipped`). Which checks are required is read from the
  branch rules (P06's `Protection`). Loom's own checks are left out, or the loop could never start.
- *"Every finding is judged"*: by the decider (`Decider::judge_findings`, R-d), as every judgment
  call is (umbrella §5). In tests, P05's stand-in, widened: it sends `critical` and `important`
  findings to fix and rules `minor` ones with the reason "minor: changes no behaviour" (decision
  0008's rule).
- *"goes to the worker to fix"*: to a fresh **fixer** run on the PR's branch (R-f). Umbrella §4
  makes every implementation step a fresh run; "the worker" is the role, not the earlier run.
- *"Only the Loom GitHub App posts"* and *"Branch protection requires them from the App"*: proven
  on the sandbox component repo of decision 0044, whose protection Jann sets as the setup guide says
  (R-q). theos-loom itself switches from its label `approval` to `loom-approval` only when Loom's
  server runs its repo, in stage 2 (decision 0053). P07 brings the replacement that TU-00.4 names.
- *"merges on green"*: GitHub's auto-merge, enabled by Loom with its service token; "green" here
  includes `loom-review`, `loom-contract` and `loom-approval`, which branch protection requires.
- *"within one poll interval"*: the pass of the reconciler that follows the watcher's poll that saw
  the red commit pauses the component, records R11's action and starts it (revert PR or main-fix
  story), and queues the push. Tested with a paused clock.
- *"Every merge"*: every commit that lands on a watched default branch through a PR, Loom's and
  Jann's. Jann's own are marked as his so P15 can filter them.
- *"fails the same way on the default branch"*: the same check (by name, and by job name for an
  Actions check) concluded `failure` on the default branch's head. A head result that is missing,
  or a success older than a day, is rerun first (R-x). It is a fact Loom reads, not a judgment.
- *"Every finding is judged"* and *"the worker"* apply to story PRs. PRs without a story (Jann's own)
  get fresh reviewers whose findings are listed for him, with no judging and no fix runs, so Loom
  never writes to his branches (decision 0054, R-t).
- *"Loom opens one fix for the default branch"*: a bug story Loom pushes to the component's
  `backlog/` (`origin: main-fix`, decision 0051), which runs through the normal loop.
- *"reruns their checks"*: updates each held PR's branch with the default branch
  (`PUT /pulls/{n}/update-branch`), so CI runs on a merge that contains the fix. A plain rerun would
  test the old merge again.

## 3. Scope

**In:**
- **`loom-github`** (new crate, decision 0050): the App client (moved from `loom-gate::github`), the
  service-token client (P05's `gh` calls, moved from `loom::github`), the watcher's polling and
  snapshot diff, check-run posting, job logs, PR files, labels, auto-merge, update-branch, revert
  PRs. Its ports and fact types.
- **`loom-notify`** (new crate, decision 0050): the `Notifier` port and its ntfy adapter.
- **The event bus**: event types (`loom-core::event`), the `events` log and per-reader cursors
  (`loom-store::events`), the doorbell and the CLI `NOTIFY` bridge (`loom::bus`).
- **Snapshots**: watched PRs and default-branch commits in PostgreSQL (`loom-store::github`).
- **The merge pipeline**: new reconciler rules and steps for stories `in-review`: CI fix runs,
  main-shared failures, the review loop, posting Loom's three checks, `needs-jann`, auto-merge,
  keeping branches up to date, carrying a review across a base update; R11; the review queue.
- **Two new worker roles**, `reviewer` and `fixer`, in `loom-core::kit::Role`, their briefs, run
  checks and verdicts. Their overlays are in the kit fork as **kit 1.3.0** (a fork PR that waits
  for Jann, decision 0030).
- **`Decider` widened**: `judge_findings`, `red_main` (R-d).
- **`loom approve <repo> <pr>`**: records Jann's approval for a head SHA (R-o).
- **`loom-plan`**: `origin: main-fix`; `sensitive_paths` in `component.toml` (decision 0052); their
  JSON schemas.
- **Main-fix stories**: rendered and pushed like P06's compliance stories (R-l).
- **The review queue** table and its risk score (R-n). P15 shows it.
- **Tests** for every TU-07 AC; a live test (ignored) against the sandbox component repo.
- **`loom-gate`**: R6's exact-revert exception (R-u); `may_start` admits `main-fix` under `RedMain`
  (R-y).
- **The protected PR** (its own, waits for Jann): decisions 0050–0057 (0056 and 0057 add P22 and
  P23 to the umbrella, with their ACs and the stage-1 order in `CLAUDE.md`); `docs/repo-contract.md` R6
  (the exact-revert exception, R-u); umbrella edits: T1 (the
  crates `loom-github` and `loom-notify`), §2.1 (`origin: main-fix`), §3.2 (Loom pushes main-fix
  stories as it pushes compliance stories); `docs/gate.md` §6 (`loom-approval` replaces `approval`
  in stage 2, not with P07).

**Out:** the real decider (P11); the cockpit's approve button, the review queue's page and its
actions *looks good*, *flag* and *revert* (P15); the merge order of PRs that depend on each other
(P21, TU-21.3: P07 merges in the order GitHub's auto-merge completes, and updates one branch at a
time, R-j); budgets and concurrency beyond P05's `max_runs` (P08: fixer and reviewer runs count
against `max_runs` from the start); switching theos-loom's own gate to `loom-approval` (stage 2,
decision 0053); webhooks (umbrella §11; Loom has no inbound route behind the VPN, T8); moving P06's
audit from `git ls-remote` to the watcher (git stays git, T5).

**Order.**
1. The protected PR (decisions, umbrella and gate.md edits) and this spec's PR go up together; both
   wait for Jann.
2. P05 merges before P07's implementation starts. The plan's **first task checks P05's §7
   interfaces against `main`**: `loom_core::decider::Decider`, `loom_core::reconcile::{Facts, Step,
   next_steps}`, `loom_store::runs` (run records, `story_prs`, `RunLookup`), `loom::step::pr_state`
   (P05 code: `poll_pr`), the `loom::github` `gh` wrapper, the worker image, the test stand-in and
   the sandbox fixtures. A difference in a name or a path is adapted in the plan and noted in the PR. A
   missing capability, or one that behaves differently from P05's spec, stops the work and goes to
   Jann.
3. Jann sets the App's new permission (Actions read) and the sandbox repo's branch protection
   (§5.9) before the live test.
4. The fork PR (kit 1.3.0) waits for Jann. P07's implementation PR pins the fork branch until the
   tag exists, then `kit-v1.3.0` (P04's pattern).

## 4. Decisions

### 4.1 Decided by Jann (refinement, 21 Dec 2026)

| # | Decision | Record |
|---|---|---|
| D1 | **One integration layer per external service, each its own crate.** Every GitHub read and write goes through `loom-github`; nothing else calls `gh` or GitHub's API. The notifier is `loom-notify`. Later services (Claude usage, …) get the same. T1 gains the crates. | 0050 |
| D2 | **An internal event bus**: a durable log in PostgreSQL, appended by every source (GitHub, runs, the Claude CLI, state moves, the CLI), with an in-process doorbell after each append and PostgreSQL `NOTIFY` only for writes from another process. Each reader keeps a cursor. The reconciler decides from snapshots and state; events wake it. Reviewed by a fresh subagent during refinement. | 0050 |
| D3 | **The App gets Actions read** (job logs). Jann sets it. Labels, auto-merge, update-branch and revert PRs use Loom's service token, so the App still never commits or opens PRs (T4a). | 0050 |
| D4 | **A fix for the default branch is a bug story** Loom pushes to the component's `backlog/` (`origin: main-fix`, `loom: ready`), through the normal loop and gate, as compliance stories are (decision 0035). R11's "fix" is the same. | 0051 |
| D5 | **Risk score from data**: `sensitive_paths` (globs) in `component.toml`, and a score computed in code from size, sensitive and protected paths touched, a review that ended as best effort with open findings, and the number of fix rounds. The queue shows the reasons. | 0052 |
| D6 | **theos-loom switches to `loom-approval` in stage 2**, when Loom's server runs its repo. Until then nothing may hold the App's key for it: no server before P11, never in CI, never on Jann's PC where Claude's sessions run. P07 builds and proves the whole mechanism on the sandbox. (This replaces Jann's first answer, "switch now", after the problem was found.) | 0053 |
| D7 | **PRs without a story get the review loop too** (Jann's own, and his hand sessions'): fresh reviewers against the directives and the vision, findings listed on the PR, no judging and no fix runs, so Loom never writes to his branches (R-t). | 0054 |
| D8 | **An exact revert may remove the tests its commit added.** R6 passes a test deletion when the PR's change is exactly the inverse of one commit on the default branch, checked in code. A contract change in `docs/repo-contract.md` (protected PR). So R11's revert never waits for Jann because of the tests it takes back (R-u). | 0055 |

### 4.2 Claude's calls (Rulings, for Jann to check)

- **R-a REST only, with conditional requests.** The watcher uses GitHub's REST API (T5): `GET
  /repos/{o}/{r}/pulls?state=open`; for a head SHA it hasn't seen, `GET /commits/{sha}/check-runs`
  (with `app.id`, check suite id and attempt) and `GET /commits/{sha}/status`; for a PR that left
  the open list, `GET /pulls/{n}`; for the default branch, `GET /compare/{last}...{head}` and the
  checks of each new commit. Each `GET` sends the stored `ETag` (`If-None-Match`); a `304` costs no
  primary rate limit. Reads use the App's installation token. — GraphQL isn't allowed by T5. —
  Cost if wrong: a query module.
- **R-b The bus.**
  - `events` (seq `bigint` identity, time, source, kind, subject: project, component, repo, PR
    number, item key, run id; payload `jsonb`; idempotency key, unique) and `event_cursors` (reader,
    last seq).
  - **Append:** one function in `loom-store::events`. Its last statement before the insert takes a
    constant transaction-level advisory lock (`pg_advisory_xact_lock`), after any per-item `FOR
    UPDATE` lock (P02's `apply`), so commit order equals `seq` order across the server and the CLI. A
    reader of `seq > cursor` never skips a late commit. A rolled-back append leaves a gap; readers
    don't care. An append whose idempotency key exists is a no-op.
  - Event kinds are a typed enum in `loom-core::event` (serde, tagged).
  - **Doorbell:** after the commit, `loom::bus` sends a `tokio::sync::watch` tick. The CLI's
    appends send `NOTIFY loom_events`, and one `PgListener` in the server turns it into the same
    tick (P02's state sync listens on `loom_state` this way).
  - **Delivery is at least once.** A reader whose effect is a row writes it in the cursor's
    transaction; an outside effect (an ntfy push) is recorded as an intent row keyed by the event,
    then sent, then marked sent. A crash in between may send it twice.
  - **Retention:** events older than 30 days are pruned, never above the lowest cursor (T7's
    window). The pruning runs in the service's daily schedule (P19 owns its deployment).
  - P02's state moves and P05's run ends append a bus event in the same transaction as their own
    record. The per-token run stream stays in P03's tables. Whether P13's live stream uses the bus
    `seq` as its event id is P13's call; the envelope allows it.
  - — Decision 0050. — Cost: one migration and one module.
- **R-c Snapshots are the facts; events only wake.** `loom-store::github`: `gh_prs` (repo, number,
  state, head and base SHA, base ref, labels, draft, auto-merge on, ETag, seen at), `gh_checks`
  (repo, head SHA, name, job name, app id, suite id, attempt, status, conclusion, details URL),
  `gh_commits` (repo, branch, SHA, parent SHA, PR number when a merge of one, CI conclusion: pending,
  green or red). P05's `story_prs` keeps the PR-to-story link, and its `state` is written by the
  watcher from `gh_prs` (one source of PR state, §5.4 item 3). The reconciler's `Facts` gains these. Every action of this phase is a reconciler step. A missed or
  repeated event costs at most one poll of delay, never lost or repeated work. — Decision 0046. —
  Cost: none.
- **R-d `Decider` widened** (`loom-core::decider`):
  - `judge_findings(findings, ctx) -> Vec<Judgement>`, where `Judgement` is `Fix { finding }` or
    `Rule { finding, reason }`;
  - `red_main(red, ctx) -> RedMainVerdict`, where `RedMainVerdict` is `Revert` or `Fix { why }`.
    "Fix" means the decider is sure (umbrella R11); P11 decides how sure is sure.
  - The test stand-in judges as §2 says, and answers `Revert` to `red_main`.
  - — Cost: two methods.
- **R-e The reviewer run.**
  - **Role:** `reviewer`, a fresh run every round, in a new clone of the PR's head.
  - **Planning copy** (`loom-plan::copy`, P05 R-i): the story, its epic, the project and component
    directives and the vision. The design and plan are in the repo.
  - **Prompt:** the role, the story key and the round.
  - **Brief:** the PR number, base and head SHAs, the earlier rounds' rulings (so a ruled finding
    isn't raised again without new evidence) and, for the targeted review, the scope: the last fix's
    commits and the findings it fixed.
  - **It reports** through a new tool of P05's `loom kit decider` shim, `report_findings` (rmcp,
    same server `loom`). The tool takes a list of findings, each with severity `critical`,
    `important` or `minor`, a title, file and line, evidence and a suggested fix, plus a `clean`
    flag. The socket server records them in `review_findings`.
  - **Read-only:** `--disallowedTools` adds `Edit`, `Write`, `NotebookEdit`. The verdict fails when
    the run changed the tree, pushed, or called `report_findings` other than exactly once.
  - — Facts the tool recorded, not a parse of prose. — Cost: one tool and one role.
- **R-f The fixer run.** Role `fixer`, a fresh run in a new clone of the PR's head, with the
  implementer's planning copy (story and directives). The brief holds either the failing checks
  (name, job, the log excerpt: the last 400 lines of each failed step, from `GET
  /actions/jobs/{id}/logs`, or the check run's `output` when it isn't an Actions job) or the findings
  to fix with their judgements. It commits with P05's `commit-msg` hook (R8 trailers) and pushes to
  the PR's branch. It opens no PR. The verdict: clean tree, pushed, R8 on the new commits; for a
  review fix, every finding to fix is answered in the run's final message by a commit or a reason
  (checked by count, as P05 R-l). — Cost: one role.
- **R-g The review loop** (story `in-review`, CI green):
  1. Round *n* (1 ≤ *n* ≤ 5): a reviewer run. When its report is `clean` or has no findings, the
     loop ends **clean**.
  2. `Decider::judge_findings`. When nothing is to fix, the loop ends clean (every finding ruled).
  3. A fixer run with the findings to fix. Its push makes CI run again; the next round starts when
     CI is green again (a red CI goes through R-h first).
  4. After round 5's fix: one **targeted review** (a reviewer scoped to that fix, R-e), then the loop
     ends as **best effort**. Its findings are judged; the ones judged `Fix` stay open, and no
     further fix runs.

  The rounds, findings and judgements are stored in `review_rounds` and `review_findings`.
  `loom-review` is posted as `in_progress` when round 1 starts, and as `success` when the loop
  ends. Its summary lists the rounds and the open findings; best effort says so (decision 0008).
  The PR body's "Loom" section (P05 R-n) gets the same list. A failed reviewer or fixer run retries
  once (P05 R-e, R-f), then the story is `blocked`. — Cost: none.
- **R-h CI fix runs.** When a PR's CI concludes red, each failed required check is classified
  (R-k):
  - **The PR's own:** a fixer run with the logs.
  - **Shared with the default branch:** the PR is **held** (R-l).

  After **3 CI fix runs** on one PR without green, the story is `blocked` with the checks and runs
  named, and P11's decider takes it over (umbrella §3.3's "then goes to the decider"). Held time
  and held reruns don't count. — Cost if wrong: a number in the config, `ci_fix_runs` (default 3).
- **R-i Loom's three checks**, posted by the App through `loom-github` on every new head SHA of a
  watched PR:
  - **`loom-contract`:** P06's `contract::evaluate` and `post`, unchanged.
  - **`loom-approval`:** `success` with "no protected paths" when the PR touches none (P06's R5
    match, read from the base). Otherwise `failure`, "waits for Jann", until an approval exists for
    this head SHA (R-o).
  - **`loom-review`:** `in_progress` while the loop runs, `success` when it ends. It is never
    `failure`: a loop that can't finish blocks the story instead, and the check stays
    `in_progress`.

  A head that moves gets fresh posts; an old head's checks no longer count on GitHub.
  `ApprovalLookup` (P06's port) is implemented from the approvals table. — Cost: none.
- **R-j Keeping branches up to date** (R3 requires it). The default branch moving leaves PRs behind.
  For one PR at a time per repo, Loom updates the branch (`PUT /pulls/{n}/update-branch`, service
  token):
  - **Which PR:** the first in the stories' build order that is green, reviewed and approved, and
    behind.
  - **Carrying the review over:** when the PR's own change is unchanged (`git patch-id --stable` of
    `merge-base..head` equal before and after), Loom re-posts `loom-review` `success` on the new head
    with "carried over from <sha>". Otherwise a new round starts.

  P21 later sets the order. — No merge queue: it needs an organization-owned repo. — Cost: one PR
  waits a CI run per merge ahead of it.
- **R-k "Fails the same way on the default branch"** is a fact Loom reads, not a judgment
  (directive 6). The rule is R-x. — Cost if wrong: a flaky check classified as the PR's gets one fix
  run.
- **R-l Main-fix stories** (decision 0051). One per component and failing check while open:
  - **Where:** `components/<component>/backlog/bug-main-fix-<n>.md`, with `type: bug`, a key as P06
    R-n gives it, `origin: main-fix` and `loom: ready`. Pushed by the state sync as P06 §5.11 pushes
    compliance stories (only a new file, never over one).
  - **Content:** the failing check, the default branch's SHA and the log excerpt, and one criterion:
    "`<check>` passes on the default branch".
  - **Held PRs:** `held_prs` (PR, check, story) records which PRs wait. When the default branch
    turns green for that check, every held PR gets the update of R-j's call (`update-branch`),
    outside R-j's one-at-a-time order, and is released.
  - The story is closed like P06 R-o (open until its check passes on the default branch).

  — Cost: none.
- **R-m R11.** A `gh_commits` row of a watched default branch that turns `red` (a required non-Loom
  check concluded `failure`) and whose parent was `green` is a red main after a merge. In the next
  reconciler pass:
  1. **Pause** the component with `PauseCause::RedMain { sha }` (P06's cause).
  2. **Decide.** `Decider::red_main` decides between a revert and a fix.
  3. **Revert:** Loom's service makes the revert. It clones, runs `git revert --no-edit <sha>` on the
     branch `loom/revert-<short sha>`, pushes with the service token, opens the PR (`Revert: <the
     merged PR's title>`, Conventional Commits `revert:`) and enables auto-merge.

     The revert PR runs no review loop. Its `loom-review` is posted `success`, "revert of a reviewed
     change". `loom-contract` and `loom-approval` apply as to any PR. A revert of a protected change
     waits for Jann, like the change itself.
  4. **Fix:** a main-fix story (R-l).
  5. **Notify** Jann through `loom-notify`: what turned red, which merge, what Loom does.

  The pause clears when the default branch's head is green again. One red main gets one R11 action
  (keyed by the SHA). — Cost: none.
- **R-n The review queue and its risk score** (decision 0052).
  - **Table:** `review_queue` (project, component, repo, merge SHA unique, PR, story or none, by
    Jann, merged at, score, reasons as `jsonb`, state `open`).
  - **Input:** the PR's files (`GET /pulls/{n}/files`) at merge time.
  - **Score:** the sum of weights:
    - size: lines changed / 100, capped at 5;
    - sensitive paths (`component.toml` `sensitive_paths`) touched: 5;
    - protected paths touched: 3;
    - review ended as best effort with open findings: 4 + 1 per open finding;
    - fix rounds: 1 per round after the first;
    - main-fix or revert: 2.

    Each part that counts adds a plain-words reason ("touched sensitive paths: …"). The weights are
    constants in one module (`loom-core::risk`).
  - **Ordering:** risk, then age. P15 shows it.

  — Cost if wrong: weights change in one module, or move to `loom.toml` later.
- **R-o `loom approve <repo> <pr>`.** Run by Jann where Loom's server runs (P15's cockpit later
  calls the same library function). It reads the PR's head SHA through `loom-github`, records an
  approval (repo, PR, head SHA, actor Jann, time) in `approvals`, and appends a bus event (CLI write,
  `NOTIFY`). The server's next pass posts `loom-approval` `success` for that SHA, removes nothing
  (`needs-jann` stays as the visible hint), and enables auto-merge. An approval covers only its head
  SHA, or the head Loom moved it to with the PR's change unchanged (R-w). The App's key stays in the
  server (T4a). — Cost: none.
- **R-p Auto-merge and `needs-jann`.** With Loom's service token:
  - **`gh pr merge --auto --squash` (no REST endpoint):** enabled when a story's PR reaches
    `in-review` and touches no protected path, or once `loom-approval` is `success` for a protected
    one.
  - **The label `needs-jann`:** added when the PR touches a protected path (`POST
    /issues/{n}/labels`). It's a hint only; the gate is `loom-approval` (R5).

  GitHub merges when every required check passes. The watcher records the merge in `gh_prs` and
  `story_prs`; P05's `in_review` rule moves the story to `merged` (`Cause::PrMerged`). — Cost: none.
- **R-q The live test** (`crates/loom-github/tests/protection_live.rs`), ignored with `#[ignore =
  "needs the Loom GitHub App, its key, a worker token and the sandbox component repo with branch
  protection set; run by hand (decision 0044)"]`:
  1. On the sandbox component repo, it opens a PR from a fresh branch with the worker token.
  2. With that token it posts a commit status `loom-review` = `success` (a fine-grained token can't
     create check runs; statuses are the spoof it can make). It also tries a check run, and asserts
     the `403`.
  3. It asserts that the PR stays blocked (`mergeable_state` `blocked`), and that the rules name the
     App's id on all three checks.
  4. Then it posts all three checks through the App and asserts the PR becomes mergeable.
  5. Finally it closes the PR and deletes the branch.

  The setup guide (`crates/loom-github/README.md`) says how Jann sets the protection: the three
  checks, each with "GitHub App: Loom" as its source. — Cost: test code only.
- **R-r The fake GitHub** for CI: `loom-github`'s ports have in-memory fakes behind a `testing`
  feature (P06's pattern), driven by a script of PR and check states over time. The fake `claude` of
  P05 gains a reviewer script (calls `report_findings`) and a fixer script (commits, pushes). The fake
  `gh` handles `pr merge --auto`. — Cost: test code only.
- **R-s Configuration** (P05's TOML, R-r there): `[merge]` `ci_fix_runs` (3), `review_rounds` (5),
  `log_excerpt_lines` (400), `main_result_max_age` (24 h), `conflict_fix_runs` (2); `[notify]`
  `ntfy_url`, `topic`, and the **name** of the environment variable holding its token (T8). Unknown
  keys are errors. — Cost: none.
- **R-t PRs without a story** (decision 0054): every open PR of a watched repo that has no story in
  `story_prs` and isn't one of the service's own PRs (`service_prs`, R-v).
  - **Review:** once its CI is green, one reviewer run against the directives and the vision. It gets
    no story, and its brief says so. The findings go on the PR as `loom-review`'s summary and as a
    PR comment, and `loom-review` is posted `success` "reviewed, findings listed for Jann".
  - **No judge, no fixer:** Loom never writes to the branch, and no round follows.
  - **A new head:** a new review, unless the patch-id is unchanged (R-j's carry-over).
  - **Other checks:** `loom-contract` (P06 R-e: R4 "no story", R7 not applied) and `loom-approval`
    post as for any PR. No auto-merge is enabled, and Jann merges his own.
  - **Review queue:** the merge enters it marked as his.

  Reviewer runs on these PRs count against `max_runs` like every run. — Cost: usage per PR of
  Jann's.
- **R-u The exact-revert exception in R6** (decision 0055).
  - **The rule:** a PR passes R6's test-deletion ratchet (`no-fewer`) without approval when its
    change is exactly the inverse of one commit *C* on the default branch: `git diff merge-base..head`
    equals `git diff C..C^` (byte-equal patch). It is computed in `loom-gate`'s contract input and
    applied in R6's rule.
  - **Every other part of R6 still applies:** `no-more` rules, thresholds, protected paths.
  - The contract document's R6 section says so; that edit goes in the protected PR.

  — Cost if wrong: one function; the reviews see every revert in the queue.
- **R-v The service's own PRs.** Revert PRs (R-m) are recorded in `service_prs` (repo, number, kind
  `revert`, the reverted SHA, opened at). `loom-review` treats them as R-m says. The review queue
  marks them "Loom revert", not Jann's. `RunLookup` returns no run for them (P06 R-e), so R7 and R8
  apply as to Jann's. — Cost: none.
- **R-w The approval and the review carry over a base update.** When Loom updates a branch (R-j,
  `release_held`) and the PR's own change is unchanged (patch-id), Loom copies the approval to the
  new head (`approvals.carried_from`) and re-posts `loom-approval` and `loom-review`. Any other new
  head drops both. So a protected PR approved once doesn't need Jann again for every merge ahead of
  it. — Cost: none.
- **R-x Shared failures, one rule.** A failed required check of a PR is **shared** when the default
  branch's head has a concluded `failure` for the same check. It is the **PR's own** when the head's
  latest result is `success` and is younger than `main_result_max_age`. Otherwise (no result, or an
  older success) Loom reruns that check on the default branch's head (`POST
  /actions/runs/{id}/rerun`, all jobs, service token), holds the PR, and classifies once the rerun
  concludes. The PR's own check run and the default branch's are compared by check name, and by job
  name for Actions checks. — It catches an advisory or a yanked crate that appeared after the
  default branch's last green run, without rerunning the default branch for every red PR. — Cost if
  wrong: the age, in the config.
- **R-y A red-main pause** (`RedMain`, P06's cause):
  - **What starts:** `may_start` gains `origin: main-fix` under a `RedMain` pause, as it admits
    `compliance` under `Drift` (P06 code, `loom-core::component`). No other run starts in the paused
    component.
  - **What continues:** runs already running finish, and fixer and reviewer runs of PRs in review
    may still start (they don't touch the default branch).
  - **What stops:** `update_branch` and enabling auto-merge. An enabled auto-merge can't complete,
    because strict protection needs an up-to-date branch.
  - **One action per red commit:** the open R11 action for that SHA *is* the fix for it. PRs that fail
    because of it are held under that action, and no separate main-fix story opens for them. They
    are released when the head is green again (R-l's release).

  — Cost: none.
- **R-z Merge conflicts.** A PR whose `update-branch` answers `422`, or whose mergeability is
  `dirty`, gets a fixer run with a "conflict" brief: merge the default branch, resolve, run the
  checks, push. At most `conflict_fix_runs` (2) per PR, then `blocked` with the conflicting files.
  The PR's change then differs, so the review starts a new round. — Cost: none.
- **R-aa The round cap counts per PR**, across base updates: a review restarted after a base update
  continues the count, and the cap of 5 rounds is per PR, not per restart. The risk score's fix
  rounds count the same rounds. — Cost: none.

## 5. Design

### 5.1 Crates and modules

One job per module (directive 1); each names its tool or crate (directive 2).

| Crate · module | Job | Tool or crate |
|---|---|---|
| `loom-github::app` | App auth, installation tokens (moved from `loom-gate::github`) | `reqwest`, `jsonwebtoken` (as today, decision 0043) |
| `loom-github::service` | the service-token client: `gh pr create/edit/close/merge --auto`, labels, update-branch, reruns (moved from P05's `loom::github`) | `gh` CLI, `reqwest` |
| `loom-github::rest` | conditional GET with ETag, pagination, rate-limit answers | `reqwest` |
| `loom-github::watch` | one poll of a repo → a new snapshot; `diff(old, new) -> Vec<Event>` (pure) | – |
| `loom-github::checks` | posting check runs (moved), `in_progress` and `completed` | – |
| `loom-github::logs` | job logs and their excerpt | `reqwest` (follows the redirect) |
| `loom-github::ports` | `GithubReader`, `CheckPoster` (moved from `loom-gate::ports`), `PrWriter`, `Watcher`; fakes behind `testing` | – |
| `loom-notify` | `Notifier` port; ntfy adapter | `reqwest` |
| `loom-core::event` | the event enum and subject | `serde` |
| `loom-core::risk` | the score and its reasons (pure) | – |
| `loom-core::decider` | + `judge_findings`, `red_main` | – |
| `loom-core::kit` | `Role::Reviewer`, `Role::Fixer`; brief fields for both | `serde`, `schemars` |
| `loom-core::reconcile` | + the rules of §5.3 | – |
| `loom-store::events` | `events`, `event_cursors`, `append`, `read_after` | `sqlx` |
| `loom-store::github` | `gh_prs`, `gh_checks`, `gh_commits`, ETags | `sqlx` |
| `loom-store::merge` | `review_rounds`, `review_findings`, `approvals`, `held_prs`, `review_queue`, `r11_actions` | `sqlx` |
| `loom-plan` | `Origin::MainFix`; `sensitive_paths`; schemas | `serde`, `schemars`, `globset` |
| `loom-gate` | depends on `loom-github` for the fact types; R6's exact-revert exception (R-u) | `git` |
| `loom` `bus` | doorbell, `NOTIFY` bridge, the pruning job | `tokio::sync::watch`, `sqlx::PgListener` |
| `loom` `watch_task` | polls every watched repo each `poll_interval`, stores snapshots, appends events | `loom-github` |
| `loom` `step/*` | `ci_fix`, `hold`, `release_held`, `review_round`, `judge`, `review_fix`, `conflict_fix`, `post_checks`, `auto_merge`, `update_branch`, `red_main`, `revert`, `queue_merge`, `notify` | – |
| `loom` `approve_cmd` | `loom approve` | `clap` |
| `loom` `kit_cmd` | + `report_findings` in `loom kit decider` | `rmcp` |
| `loom` `verdict` | + reviewer and fixer checks | `loom-run::check` |

The migration is the next free number after P05's. A new step is one module plus one line in the
step dispatch; a new event kind is one variant; a new bus reader is one module plus one line where
the server starts its readers.

### 5.2 The kit (fork, kit 1.3.0)

A fork PR on `FPGSchiba/bmad-method`, waiting for Jann (decision 0030):
- `overlay/reviewer.md`: review the PR against the story, the directives (`CLAUDE.md` and the docs
  it names) and the vision, with superpowers' `requesting-code-review` reviewer prompt as its base.
  Read only. Report with `mcp__loom__report_findings` exactly once. A finding ruled in an earlier
  round is raised again only with new evidence. A targeted review looks only at its scope.
- `overlay/fixer.md`: fix exactly the failing checks or the findings given, with
  `test-driven-development` and `verification-before-completion`. Commit and push to the PR's
  branch. Never open a PR, never weaken a check. A finding it can't fix without a design change goes
  to `ask_decider`.
- `hooks/hooks.json` and the stop hook: the reviewer's and the fixer's stop conditions (R-e, R-f).
- The manifest's version `1.3.0`, the README's change list; tag `kit-v1.3.0` after the merge.

### 5.3 The pipeline (reconciler rules)

Facts gain, per story `in-review`: its PR's snapshot (head, checks, labels, auto-merge), whether its
CI is green, red (with the classified failures), pending; its review rounds; its held state; its
approvals. Per watched default branch: its commits since the last pass with their CI and merged PR.

| Item and state | Condition | Step |
|---|---|---|
| PR, new head SHA | – | `post_checks`: `loom-contract`; `loom-approval`; `needs-jann` if protected |
| story `in-review` | PR has no auto-merge and is allowed (R-p) | `auto_merge` |
| story `in-review` | CI red, a failure is the PR's own, fix runs < 3 | `ci_fix` (fixer run with logs) |
| story `in-review` | CI red, a failure is shared or still unclassified | `hold` (rerun on default branch if needed, main-fix story if none open) |
| story `in-review` | CI red, fix runs = 3 | `block` |
| story `in-review`, held | its check green on the default branch | `release_held` (update-branch) |
| story `in-review` | CI green, no loop yet or the last fix pushed | `review_round` (reviewer run; `loom-review` `in_progress`) |
| story `in-review` | reviewer passed | `judge` (decider); nothing to fix → `loom-review` `success` |
| story `in-review` | judged with fixes, round < 5 | `review_fix` (fixer run) |
| story `in-review` | round 5 fixed | `review_round` targeted, then end best effort |
| story `in-review` | reviewed, approved, behind the default branch, first in order | `update_branch` (carry the review over, R-j) |
| story `in-review` | conflict (`dirty`, or update-branch `422`), conflict fixes < 2 | `conflict_fix` (fixer run, R-z) |
| PR without a story | CI green, no review for this change yet | `review_round` (findings listed, no judge, R-t) |
| story `in-review` | PR merged (`story_prs.state`, written by the watcher) | P05's move → `merged` |
| default branch | new merge commit | `queue_merge` (review queue, R-n) |
| default branch | commit red, parent green, no R11 action for it | `red_main` (pause, decide, `revert` or main-fix story, `notify`) |
| default branch | head green, component paused by `RedMain` | clear the cause |

Every move goes through P02's `StateStore::apply` with an idempotency key built from the item, the
target and the run or SHA. Every GitHub write is keyed too (a check post by name and head SHA; a
revert by red SHA), so a step executed twice after a crash acts once or harmlessly twice.

### 5.4 Fit with P05's code

Checked on 22 Dec 2026 with P05's implementation session, at `phase/P05-story-loop` HEAD `92e3097`
(B14 still open, B15–B17 to come). The plan's first task repeats the check on `main` (§3, Order).
P05's code differs from its spec in places; P07 adapts to the code:

1. **`Decider`** (`loom-core/src/decider/mod.rs`) has no default bodies. Four test implementations
   exist: the stand-in, `Failing`, `Escalating` and `Custom`. P07 adds `judge_findings` and
   `red_main` to all four. There are no default bodies, so a missing implementation fails to compile
   rather than failing at run time.
2. **Facts** cover epics and stories only (`ItemFacts`). P07 adds a top-level `repos` part: per
   watched repo, its PRs without a story, its service PRs and its default branch's new commits.
   Repo-level rules produce repo-level steps.
   - `PrFact` grows the snapshot's fields: head, checks, labels, auto-merge, CI verdict.
   - `in_review` keeps yielding **one step per story per pass**: the pipeline of a story is
     sequential, and passes are frequent. Its arms grow as in §5.3.
   - A story's merge commit is filled from `gh_prs` (P05 fills it for epics only).
3. **PR state.** `story_prs` keeps its job, the link between a PR and its story and run (`run_id`
   stays `NOT NULL`). PRs without a story live only in `gh_prs`. Its `state` column is written by the
   watcher from `gh_prs` instead of by `PollPr`.
   - `PollPr` and `step/pr_state.rs` go away. The watcher watches the planning repo too, so the
     slicing PR in `review` mode keeps working.
   - The readers of `story_prs` (`facts/prs.rs`, `merge_slicing.rs`, `retry.rs`,
     `finish_implementer.rs`) are unchanged.
4. **The `gh` wrapper moves into `loom-github`.** The PR view types it shares with `loom-run`'s
   checks (`PrView`, `PR_JSON_FIELDS`) move down with it, so `loom-run` and `loom` depend on
   `loom-github`. The `verdict::PrView` trait impl stays in `loom` as a thin adapter (orphan rule).
   The step code keeps reaching it through `StepDeps.gh`. P05's B14 `Remote` (token by variable
   name, secrets read once at start) stays the way pushes happen.
5. **Roles aren't purely additive.**
   - **Migration:** the `runs.role` check constraint widens.
   - **Exhaustive matches:** every match on `Role` gets its arms: `step/deps.rs` `RoleCaps` (new
     config keys `reviewer` and `fixer`), `start.rs`, `finish.rs`, `retry.rs`, `verdict`, and
     `loom-run`'s `check` (one check module per role).
   - **Story state:** `start.rs`'s working state becomes an `Option`: reviewer and fixer runs move
     no story state.
   - **Branch:** their branch is the PR's head branch, not `story/{key}`.
   - **Finish:** their finish never opens a PR.
   - **Files and caps:** `copy.rs` and `brief.rs` get their file lists. The per-role retry counting
     (`failure.rs` `progress`) fits as it is. The fix-run caps (R-h, R-z) are new code.
6. **The shim** (`decider_socket.rs`) parses one request type. P07 makes the request an enum (`ask`
   or `report_findings`). Findings go to their own table (`review_findings`) and their own log in the
   clone (`.git/loom/findings.jsonl`), not into `decider_calls`.
7. **Same-transaction appends.** `StateStore::apply` and `RunStore::end` open their own transactions
   today. P07 adds `apply_in(&mut Tx, …)` and `end_in(&mut Tx, …)`, and the existing functions call
   them, so the bus append shares the transaction.
   - **P02's `state_events`** stays the record of state. The bus event names the state event's id.
   - **P02's `StateListener`** (`loom_state` `NOTIFY`) stays the state sync's wake-up. The bus
     doorbell is separate, and the two may merge later.
8. **The server and config** take a new task as one field and one arm (`Server::run`'s join), and
   `[merge]` and `[notify]` as `#[serde(default)]` sections like `AuditSection`.
9. **Reuse, not rebuild:**
   - P05's fake `gh` (`tests/support/fake_gh.rs`), extended for `pr merge --auto`, labels,
     `update-branch` and reruns;
   - the fake worker (`tests/support/fake_worker/`), plus a `reviewer` and a `fixer` script;
   - the "## Loom" PR body section (`step/loom_section.rs`), which also lists review rounds;
   - `max_runs` (`facts/runs.rs` counts open runs of every role, so reviewer and fixer runs count);
   - `clone_git` for every git call on a worker's clone;
   - `StepDeps`.

### 5.5 Tests and CI

- **Pure parts** (`loom-core`, `loom-github::watch`): `diff` for every transition of a PR and of a
  default branch, including a PR that merged between polls, a red-then-green pair of commits, and
  `UNKNOWN` mergeability; `next_steps` for every row of §5.3; the risk score for each part.
- **The bus** (throwaway PostgreSQL, T4b): two concurrent appenders commit in `seq` order; a
  reader after a restart continues from its cursor; an idempotency key appends once; the CLI's
  `NOTIFY` wakes the server's tick.
- **The pipeline without a model** (`crates/loom/tests/`, Linux, CI): P05's harness (fake `claude`,
  local bare remotes, fake `gh`, throwaway PostgreSQL, test stand-in) plus the fake GitHub of R-r.
  Scripted scenarios, one per AC (§6).
- **The live test** (R-q), run by Jann.
- Every test that proves an AC carries `// AC: TU-07.n`. Coverage meets the 80 % floor.

## 6. How each AC is proven

| AC | Proof |
|---|---|
| TU-07.1 | Scenario: CI green → round 1 reviewer reports two findings → stand-in judges one fix, one ruled → fixer pushes → CI green → round 2 reports nothing → `loom-review` `success`; rounds, judgements and the ruling's reason are stored and listed in the PR body. Scenario: a reviewer that always finds something → 5 rounds, the last fix, one targeted review scoped to it, `loom-review` `success` marked best effort, open findings listed. The reviewer's run never sees an earlier reviewer's messages (run records), and its verdict fails if it wrote. A PR without a story gets a reviewer run once green, its findings in `loom-review`'s summary and a comment, no judge and no fixer. |
| TU-07.2 | Unit: Loom posts all three through the App's `CheckPoster` only, and the `loom-github` port is the only path (a test asserts no other crate depends on `reqwest` for GitHub). Live (R-q): a worker-token status named `loom-review` leaves the PR blocked; a worker-token check run is refused; the App's posts unblock it; the rules pin each check to the App's id. |
| TU-07.3 | Scenario: a PR without protected paths gets auto-merge enabled and merges once all checks are green (fake GitHub merges); a PR touching `.loom/checks.toml` gets `needs-jann`, `loom-approval` `failure`, no auto-merge; after `loom approve`, `loom-approval` `success` for that head and auto-merge; a new push drops the approval. |
| TU-07.4 | Paused clock: a merge commit turns red on the default branch; at the reconciler pass after the next poll the component is paused (`RedMain`), a revert PR exists with auto-merge, and a push was sent; with the stand-in answering `Fix`, a main-fix story is pushed instead. A red-then-green pair inside one poll still triggers it. The revert of a commit that added tests passes R6 without approval (exact inverse), and a PR that deletes one more test fails. During the pause only the main-fix story and in-review runs start. The pause clears when the head is green. |
| TU-07.5 | Every merge commit in a scripted history, including one that merged and left the open list between polls and one of Jann's own, gets one `review_queue` row with the expected score and reasons; a second pass adds none. |
| TU-07.6 | A PR's own red check → a fixer run whose brief holds the log excerpt; green → review starts only then. A check also red on the default branch → PR held, no fix run counted, one main-fix story for two such PRs; when the story's PR merges and the default branch's check is green, both held PRs get `update-branch`, and their review starts once green. A default-branch result older than the PR's run → a rerun on the default branch first. After 3 own fix runs → `blocked`. |

## 7. Interfaces other phases use

- `loom_github` (ports, App and service clients, watcher): every later phase that talks to GitHub,
  P18's onboarding and P21's merge order.
- `loom_core::event`, `loom_store::events`, `loom::bus`: P13's live stream, P14's activity log,
  P17's spend (rate-limit events), P12's notifications.
- `loom_notify::Notifier`: P12 (new escalations), P19 (Loom down).
- `loom_store::merge::review_queue` and `loom_core::risk`: P15's review queue and its actions;
  P21's spine changes enter it.
- `approvals` and the `loom approve` library function: P15's approve button.
- `Decider::{judge_findings, red_main}`: P11 implements them.

## 8. Risks

1. **P05's interfaces may differ from its spec**, and do in places (§5.4, checked with P05's
   implementation session). The plan's first task checks them against `main`; a missing capability stops the
   work and goes to Jann (§3, Order).
2. **Fine-grained tokens and statuses.** The live test assumes a worker's token can post a commit
   status (`Commit statuses: write`) but not a check run. If the sandbox token lacks the status
   permission, the test grants it on a separate test token, so the spoof is real.
3. **`update-branch` makes a merge commit on the PR's branch**, authored by the token's user (Jann).
   R8 skips merge commits (decision 0041); the patch-id carry-over (R-j) compares the PR's own change
   only.
4. **Job logs redirect** to a short-lived URL, and logs may be large. The excerpt is the tail of each
   failed step, capped by `log_excerpt_lines`.
5. **Flaky checks**: classified as the PR's own unless the default branch fails the same check too.
   A flaky check costs a fix run that may find nothing to fix; its verdict then fails and it retries
   once (P05 R-e). The reviews see it in the activity.
6. **The size of the phase.** It's comparable to P05. The plan splits it along the modules of
   §5.1. The crate move (`loom-github` taking the App client and P05's `gh` calls) comes first and
   changes no behaviour.

## 9. Left to the builder

Exact type, field, table and module names; the event enum's variants beyond §4's; the prompt texts
of the two roles (short: role, story key, round; the kit carries the rules); the `report_findings`
schema's field names; index choices; the fake GitHub's script format; the ntfy message wording; log
lines.
