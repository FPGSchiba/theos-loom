# Decision log

Decisions taken by Jann. Each one is a numbered record (`NNNN-<slug>.md`) added in a PR that waits
for Jann. During the trial these include his answers in the decider's place; later, Loom writes
its precedents the same way (umbrella §5.4).

| Date | Decision |
|---|---|
| 2026-11-27 | Umbrella spec version 6 accepted: Loom is built by hand with its own loop as the trial (stage 1), then the editor is onboarded, then the rest. |
| 2026-11-27 | Agents write all code, engine included; Jann reviews after merge. PRs merge on green except for protected paths. |
| 2026-11-27 | A Loom GitHub App is the only identity that posts the review, contract and approval checks; commits stay under Jann's identity. |
| 2026-11-27 | The store is PostgreSQL on Jann's dedicated database VM; tests use a throwaway database. |
| 2026-11-27 | The workflow kit is a BMad fork from v6.12.0 with superpowers replacing BMad's implementation phase. |
| 2026-11-27 | CI on GitHub-hosted runners; theos-loom, theos-editor and Theos-Engine go public: [0001](0001-hosted-runners-and-public-repos.md). |
| 2026-11-27 | MIT licence for theos-loom, theos-editor and Theos-Engine: [0002](0002-mit-licence.md). |
| 2026-11-27 | A check is a required status check; TU-00.2 holds as written: [0003](0003-a-check-is-a-required-status-check.md). |
| 2026-11-27 | The local gate runs on Windows and Linux; CI on Linux only: [0004](0004-local-gate-on-windows-and-linux.md). |
| 2026-11-27 | The toolchain's default linker (`rust-lld`) instead of `mold` with `clang`: [0005](0005-default-linker.md). |
| 2026-11-27 | Every config that can switch off `ui` is protected; `lints` refuses a nested ESLint config: [0006](0006-protect-every-web-tool-config.md). |
| 2026-11-27 | No inline suppressions in `secrets` (`gitleaks:allow`) and `ui` (`eslint-disable`): [0007](0007-no-inline-suppressions-in-secrets-and-ui.md). |
| 2026-11-28 | The final review loop judges every finding, stops when none is worth fixing, and after 5 rounds ends as best effort with one last fix and a targeted review: [0008](0008-judged-review-loop.md). |
| 2026-11-28 | Review fixes inside a PR that already waits for Jann may change protected paths without asking first: [0009](0009-review-fixes-in-a-protected-pr.md). |
| 2026-11-28 | P03 runs before P02, against the stage-1 order: [0010](0010-p03-before-p02.md). |
| 2026-11-28 | Podman only; the container code is built on Linux only: [0011](0011-podman-and-linux-only-container-code.md). |
| 2026-11-28 | Each run gets its own local clone as its fresh worktree: [0012](0012-a-local-clone-per-run.md). |
| 2026-11-28 | Runs reach the public web through a logging proxy, for research; the home LAN and private ranges stay blocked: [0013](0013-open-web-for-research.md). |
| 2026-11-28 | Container tests run Podman on Linux and may pull images pinned by digest: [0014](0014-container-tests-pull-pinned-images.md). |
| 2026-11-28 | A cap per token kind, and a spend cap per run: [0015](0015-a-cap-per-token-kind-and-a-spend-cap.md). |
| 2026-11-28 | New models and CLI versions work without a code change; prices are data; every run uses the latest CLI: [0016](0016-new-models-without-a-code-change.md). |
| 2026-11-28 | Raw run streams live in PostgreSQL, from P03: [0017](0017-raw-streams-in-postgresql.md). |
| 2026-11-28 | Runs sign in with a `claude setup-token` token and skip permission prompts: [0018](0018-run-sign-in-and-permissions.md). |
| 2026-11-28 | The planning repo follows the BMad PO's ticket tree, so her tools work on it: [0020](0020-planning-repo-follows-the-po-ticket-tree.md). |
| 2026-11-28 | `loom: ready` or `paused` starts and pauses work; dropped is the PO's own status; priority is the build order: [0021](0021-loom-ready-and-build-order.md). |
| 2026-11-28 | `loom plan check`: mistakes are errors everywhere, unfinished work only in ready epics: [0022](0022-check-errors-everywhere-completeness-when-ready.md). |
| 2026-11-28 | Directives are named; a marked contradiction is an error: [0023](0023-directive-names-and-contradiction-marks.md). |
| 2026-11-28 | Every epic and story has a project-unique key; criteria ids are key plus number; `needs` holds cross-component prerequisites: [0024](0024-keys-criteria-ids-and-cross-component-needs.md). |
| 2026-11-28 | A board move edits the one field it changes; TU-20.3 reworded: [0025](0025-board-moves-edit-one-field.md). |
| 2026-11-28 | A run's clone copies the mirror's objects instead of hard-linking them (amends 0012): [0026](0026-clone-without-hard-links.md). |
| 2026-11-29 | The epic and story transitions; a blocked item remembers where it was: [0027](0027-epic-and-story-transitions.md). |
| 2026-11-29 | `cargo xtask db` starts a throwaway PostgreSQL for the local gate: [0028](0028-xtask-db-helper.md). |
| 2026-11-29 | Run records and run events go to PostgreSQL in P05: [0029](0029-run-records-in-p05.md). |
| 2026-11-29 | Events are the truth; crash points prove restarts; the mirror is regenerated: [0030](0030-state-store-design.md). |
| 2026-11-29 | The kit's behaviour is enforced in code and tested without a model, plus one live test Jann runs by hand: [0027](0027-kit-behaviour-enforced-in-code-and-a-live-test.md). |
| 2026-11-29 | superpowers is copied into the kit at a configured tag, its references renamed to the kit: [0028](0028-superpowers-copied-into-the-kit.md). |
| 2026-11-29 | The overlay is injected per role; its logic lives in Loom's binary; the implementer's final review is blocked and logged: [0029](0029-the-overlay-is-injected-and-its-logic-lives-in-loom.md). |
| 2026-11-29 | The fork is a standalone repo from v7.0.0, and every change to it waits for Jann: [0030](0030-the-fork-is-a-standalone-repo-and-jann-merges-it.md). |
| 2026-11-29 | Timestamps use the `time` crate; `chrono` is unmaintained and refused by `cargo deny`: [0031](0031-timestamps-with-time.md). |
| 2026-11-29 | The kit drops upstream's docs site and leaves its superpowers copy unformatted: [0032](0032-the-kit-drops-upstream-docs-and-leaves-its-superpowers-copy-unformatted.md). |
| 2026-12-01 | P06 builds the contract behind interfaces, and the Loom GitHub App now: [0033](0033-contract-behind-interfaces-and-the-app-now.md). |
| 2026-12-01 | A component pause carries its causes; a drift pause clears itself when an audit passes: [0034](0034-a-component-pause-with-causes.md). |
| 2026-12-01 | Loom pushes compliance stories to the planning repo; automatic repair comes later: [0035](0035-loom-pushes-compliance-stories.md). |
| 2026-12-01 | R6's weakening rules are data, ast-grep rules counted as ratchets: [0036](0036-weakening-rules-are-data.md). |
| 2026-12-01 | The audit and the contract read repos through git, the App only for what git can't see: [0037](0037-the-contract-reads-repos-through-git.md). |
| 2026-12-01 | The implementer check fails without a task implementer and a per-task review in the dispatch log: [0038](0038-the-implementer-check-requires-subagents.md). |
| 2026-12-01 | The implementer's hook classifies subagent starts by each template's opening phrase, not by prose marker lines: [0039](0039-dispatches-are-classified-by-opening-phrase.md). |
| 2026-12-01 | An implementer's subagent starts are denied until it has loaded `loom-kit:subagent-driven-development`: [0040](0040-subagent-starts-wait-for-the-sdd-skill.md). |
| 2026-12-01 | The App client is built on `reqwest` and `jsonwebtoken` 9, not `octocrab`, which fails `cargo deny`: [0043](0043-the-app-client-on-reqwest-not-octocrab.md). |
| 2026-12-03 | R8 skips merge commits, so a branch updated from `main` passes: [0041](0041-r8-skips-merge-commits.md). |
| 2026-12-03 | R8 accepts every run of the story; the run record lists its runs by `RunId`: [0042](0042-r8-accepts-every-run-of-the-story.md). |
| 2026-12-03 | No stand-in decider in production; Loom v1.0.0 is all 20 phases, and Loom builds the rest of itself before the editor: [0043](0043-loom-v1-is-all-twenty-phases.md). |
| 2026-12-03 | Two private sandbox repos on GitHub for live end-to-end tests: [0044](0044-github-sandbox-repos.md). |
| 2026-12-03 | Loom runs ready backlog stories, without an epic: [0045](0045-backlog-stories-run.md). |
| 2026-12-03 | A reconciler drives the loop; every design lists its decisions: [0046](0046-reconciler-and-decisions-in-the-design.md). |
| 2026-12-09 | The decider coordinates workers and keeps the spine under nine ordered quality points; new phase P21: [0047](0047-coordination-and-spine-upkeep.md). |
| 2026-12-09 | Every worker uses what exists before building anything: [0048](0048-use-what-exists-in-every-worker.md). |
| 2026-12-09 | No pull request is shot and forgotten: TU-07.6, and `pr-watch` for the hand-run sessions: [0049](0049-no-pr-is-shot-and-forgotten.md). |
| 2026-12-22 | One integration crate per service (`loom-github`, `loom-notify`) and an event bus in PostgreSQL: [0050](0050-integration-layers-and-an-event-bus.md). |
| 2026-12-22 | A fix for the default branch is a bug story Loom pushes (`origin: main-fix`): [0051](0051-main-fix-stories.md). |
| 2026-12-22 | The review queue's risk score is computed from data (`sensitive_paths`): [0052](0052-risk-score-from-data.md). |
| 2026-12-22 | theos-loom switches to `loom-approval` in stage 2: [0053](0053-theos-loom-switches-to-loom-approval-in-stage-2.md). |
| 2026-12-22 | PRs without a story get the review loop too, findings listed, no fixes: [0054](0054-prs-without-a-story-are-reviewed-too.md). |
| 2026-12-22 | An exact revert may remove the tests its commit added (R6): [0055](0055-an-exact-revert-may-remove-its-tests.md). |
| 2026-12-22 | Checks run inside the worker; new stage-1 phase P22: [0056](0056-checks-inside-the-worker.md). |
| 2026-12-22 | Faster checks; new stage-2 phase P23: [0057](0057-faster-checks-in-stage-2.md). |
| 2026-12-23 | Loom treats a worker's clone as data only: capture in a sandbox container, checks on its own repository, `gh` never in a clone: [0058](0058-the-worker-clone-is-data-only.md). |
| 2026-12-23 | The worker's token is limited by GitHub: only the judged commit merges, a ruleset limits branches and tags; per-run credentials later: [0059](0059-the-workers-token-is-limited-on-github.md). |
| 2026-12-27 | Loom's own faults never count against the work: they use no retry and block nothing, Loom pauses and says why, only the failed step is tried again: [0060](0060-looms-faults-are-not-the-workers.md). |
| 2026-12-27 | An Anthropic outage is Loom's fault too; `loom status` shows what is paused (no status file); every stage of a run is recorded and tried again on its own: [0061](0061-an-anthropic-outage-is-looms-fault-and-loom-status.md). |
