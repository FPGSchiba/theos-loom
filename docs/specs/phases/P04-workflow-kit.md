# P04 · Workflow kit — phase spec

Status: approved by Jann (decider approval, trial step 1) · 29 Nov 2026
Source: `docs/specs/00-umbrella.md` §9 P04 and §4, read at umbrella **version 9**. Scope and
acceptance criteria come from there; this spec decides how.

## 1. Goal

After P04, every worker Loom starts runs with **one pinned workflow kit**: Jann's fork of BMad,
`FPGSchiba/bmad-method`, loaded as a Claude Code plugin (`--plugin-dir /kit`, P03). The kit:

- holds **BMad v7.0.0** (planning: analysis, PRD, UX, architecture, the PO's ticket tree and
  slicing) **without BMad's implementation skills**, and **superpowers** copied in at a
  configured tag (refining and building), with its cross-references renamed to the kit's
  namespace;
- carries an **unattended overlay**: when Loom starts a worker with a role (`slicer`, `refiner`,
  `implementer`), the kit loads that role's rules, blocks every tool that waits for a human, and
  checks the role's output before the run may end. Questions and approvals go to `ask_decider`;
- has a **version**, which Loom checks against the kit's manifest and records on every run;
- leaves Jann's own planning sessions with the same kit **unchanged**: no role, no overlay.

The checking logic is Rust in Loom's binary (`loom kit …`); the kit's hooks are one-line shims
that call it. Loom's tests prove every AC against the pinned kit, without a model. A live run with
a real model is built in P04 and run once after its review.

## 2. Acceptance criteria (verbatim from the umbrella)

**TU-04 BMad fork and unattended overlay**
- TU-04.1 The fork is based on the latest stable upstream tag. Its README lists every change
  from upstream.
- TU-04.2 The PO's epic and story templates, and the slicer's output, produce files that pass
  `loom plan check`.
- TU-04.3 BMad's implementation skills are removed from the kit's install. A planning session
  that asks for them is pointed to Loom.
- TU-04.4 The overlay routes every question and approval of brainstorming and writing-plans to
  `ask_decider`. No skill in a worker ever waits for a human.
- TU-04.5 The kit has a version, and a worker's activity log shows it.
- TU-04.6 The refiner writes the design and the plan to the paths of §4, with the story's ACs
  copied verbatim into the plan. The implementer has no whole-branch review loop and finishes
  with a PR.

**Reading of the criteria** (decided with Jann or forced by the facts; never a change to them):
- *"the latest stable upstream tag"* (TU-04.1) is the latest upstream release that is not a
  pre-release **when the fork is cut**: `v7.0.0` (bmad-code-org/BMAD-METHOD, 29 Nov 2026). Later
  upstream releases are pulled deliberately, in a story of their own (umbrella §4), so a test
  checks that the base is a stable tag the kit's history contains, never that no newer one exists.
  The umbrella's "v6.12.0" was the latest when it was written. v6.12.x has no PO, no ticket tree
  and no `tickets.py`, which decision 0020 needs.
- *"a worker's activity log shows it"* (TU-04.5): the activity log is P14's view of the run's
  events. P04 proves the event: every run's `Kit` event carries the version read from the kit's
  own manifest.
- *"No skill in a worker ever waits for a human"* (TU-04.4) is enforced in code (hooks, CLI flags)
  and proven without a model; a live run confirms it once after the review (D1).

## 3. Scope

**In:**
- **The fork** `FPGSchiba/bmad-method` (D5, D6): created from upstream at `v7.0.0`, with a plugin
  manifest, superpowers copied in (D2), the overlay (D3), BMad's implementation skills removed,
  Loom's keys in the PO's templates, a README listing every change, its CI, and the tag
  `kit-v1.0.0`.
- **In theos-loom:** the kit's contract in `loom-core` (roles, the run brief, `ask_decider`'s input
  and output, the worker CLI flags); the hook and check logic in `loom-run`; the `loom kit`
  subcommands; key assignment for sliced stories in `loom-plan`; the kit version check in
  `loom-run::kit`; extra mounts and environment in P03's `RunSpec`; tests for every TU-04 AC
  against the pinned kit; the live test (ignored by default) and its stub decider; READMEs.
- **A protected companion PR** in theos-loom: `uv` pinned in `gate/tools.toml` and installed in CI,
  because the TU-04.2 test runs the PO's own `tickets.py` (§5.7).
- **Decisions 0027–0030** (protected, in their own PR).

**Out:**
- Serving `ask_decider`, the stand-in decider, building the worker image with the `loom` binary
  and `uv` in it, copying planning files into the container, and turning slicer output into a
  planning-repo PR (P05).
- How the container reaches Loom's decider: P03 blocks the home LAN, so the call can't go over the
  network. P05 decides; a Unix socket mounted into the container is the expected way (§7).
- Storing decider answers and offering them to later runs of the epic (P11, TU-11.6); checkpoints
  on escalation (P11, TU-11.7, which this kit's refiner rules already describe, §5.4).
- Enabling auto-merge on the implementer's PR (P07, TU-07.3); the final review loop (P07).
- Showing the version in the cockpit (P14).
- Pulling anything from upstream `dev`/`next` or later releases.

## 4. Decisions

### 4.1 Decided by Jann (refinement, 29 Nov 2026)

| | Decision |
|---|---|
| D1 | **Behaviour is enforced in code and tested without a model, plus one live run.** Hooks block the question tool and check each role's output; Loom's tests feed them fake inputs. A live `claude -p` run on a sandbox story is a local Rust test Jann starts himself (`#[ignore]`, no Claude token on GitHub). P04 builds it; its first run comes after P04's review, and a failure becomes a follow-up PR. Decision 0027. |
| D2 | **superpowers is copied into the fork at a configured tag**, with its MIT licence. `kit.toml` names the tag; a script re-copies it; a check fails when the copy differs from the tag. One kit version pins BMad and superpowers together. The copy renames superpowers' references to its own skills (`superpowers:<skill>` → `loom-kit:<skill>`) and changes nothing else, so brainstorming → writing-plans → subagent-driven development → finishing works inside the kit; the check compares the copy with the tag plus that rename (builder check, question 9). Decision 0028. |
| D3 | **The overlay is injected per role, upstream text untouched.** Loom sets the role in the environment; a session-start hook loads that role's rules, like the overrides in theos-editor's `CLAUDE.md`. Without a role nothing changes. Decision 0029. |
| D4 | **The overlay's logic lives in Loom's binary.** The kit's hooks are shims that call `loom kit hook <event>` when a role is set. The logic reuses `loom-plan`. P05's worker image carries `loom`. Decision 0029. |
| D5 | **The fork's `main` is protected; every fork PR waits for Jann's merge**, never auto-merge. The kit is what every worker obeys. Decision 0030. |
| D6 | **The fork is a standalone public repo**, not a GitHub fork: upstream's history up to `v7.0.0`, upstream as a second remote, so no PR can target bmad-code-org by mistake. Decision 0030. |

### 4.2 Claude's calls (Rulings, for Jann to check)

- **R-a Base `v7.0.0`.** See the reading of TU-04.1. — Cost if wrong: none; v6.12 lacks the PO.
- **R-b Plugin name `loom-kit`.** Skills are named `loom-kit:<skill>`. The manifest's `skills`
  field lists BMad's module folders (`./skills/core-tools/`, `./skills/method/`,
  `./skills/toolsmith/`) and superpowers' folder; the docs say such paths add to the default scan.
  BMad's optional modules `creative` and `founder` stay in the repo but are not listed (they are
  not planning or delivery; Jann's non-goal on creative content, umbrella §1.1, makes `creative`
  unwanted in workers). — Cost if wrong: one line in the manifest.
- **R-c Removed skills**: `bmad-agent-dev` (Amelia, the developer), `bmad-build`,
  `bmad-build-auto`, `bmad-code-review`, `bmad-qa-generate-e2e-tests` and `bmad-walkthrough`.
  The umbrella names "sprint planning, build, build-auto, code-review"; v7 has no sprint planning,
  and the other three build, test or review code. `bmad-retrospective` (reviews a finished epic
  against its evidence) and `bmad-project-context` (agent instructions) stay. Each removed skill is
  deleted from the repo and entered in BMad's own `skills/method/bmod-method/retired.toml`
  (`removed`), Amelia leaves `roster.toml`, and the `bmad` agent's routing and help say, for any
  request to build, implement, test or review code: "In this kit, building runs in Loom: mark the
  epic or story `loom: ready` in the planning repo." BMad's own setup machinery must not bring them
  back: `skills/method/bmod-method/bmod.toml` drops them from `skills`, and its `update_source` and
  `required_skills`, and `skills/core-tools/bmad/assets/modules.toml`, point to the kit plugin
  (`plugin:loom-kit`, a source kind BMad already has for plugin-managed modules), so `bmad setup`
  and `bmad status` never offer to install from bmad-code-org. Upstream validators and tests that
  enforce parity with those lists are changed with them; each change is listed in the README. —
  Cost if wrong: a skill comes back with one revert.
- **R-d Kit version**: semver in the manifest's `version` (the only place it is written), starting
  at `1.0.0`; tags are `kit-v<version>` so they never collide with upstream's `v*` tags in the same
  repo. `kit.toml` holds the upstream base and the superpowers tag, not the version. — Cost if
  wrong: a tag rename.
- **R-e Version check.** `loom-run::kit` reads the manifest of the checked-out kit. When the pinned
  ref has the form `kit-v<x>`, the manifest must say `<x>`, else the kit is refused
  (`KitError::VersionMismatch`). Any other ref (a branch during development) is accepted. The
  `Kit` event gains the field `kit_version` (the manifest's version) beside `version` (the pinned
  ref). — Cost if wrong: one event field.
- **R-f Roles and the brief.** Loom starts a worker with `LOOM_ROLE` (`slicer`, `refiner`,
  `implementer`) and `LOOM_BRIEF`, the path of a read-only JSON file built by Loom's service from
  the planning repo with `loom-plan` (directive 1: shared inputs built in one place). The brief
  holds what the hooks need: format, role, the story's key, title and file, its criteria (id and
  exact text), the resolved design and plan paths, the slicer's output folder, and the name of the
  decider tool. Its type and JSON schema live in `loom-core::kit`. Nothing in the kit parses a
  story. — Cost if wrong: a field more or less in one struct.
- **R-g Design and plan paths.** `component.toml`'s `spec_path` and `plan_path` are patterns; the
  defaults are `docs/specs/stories/{story}.md` and `docs/plans/{story}.md` (umbrella §4).
  Placeholders: `{key}` (the story's key, `ED-12`), `{slug}` (the story file's stem without its
  `story-`, `spike-` or `bug-` prefix) and `{story}` (`{key}-{slug}`). Any other `{…}` is an error
  of `loom plan check` (new rule in `loom-plan`). — Cost if wrong: a placeholder more.
- **R-h `ask_decider`'s shape.** An MCP tool that Loom provides at run time (`--mcp-config`, P05),
  server `loom`, tool `ask_decider`, so the model sees `mcp__loom__ask_decider`; the kit declares no
  server. Input: `kind` (`question` or `approval`), `question`, `context`, `options` (each a label
  and its consequence), `recommendation`, `reason`, and for an approval the `document` path.
  Output: `outcome` (`answered`, `approved`, `returned` or `escalated`), `answer`, `reasons`, and
  `decided_by` (`decider`, `stand-in` or `jann`). Types and JSON schemas in `loom-core::kit`. —
  Cost if wrong: P05 and P11 change one struct before anything stores it.
- **R-i Tools that wait for a human are removed and blocked.** Loom passes
  `--disallowedTools AskUserQuestion,EnterPlanMode,ExitPlanMode` to every worker
  (`loom_core::kit::WORKER_DISALLOWED_TOOLS`; `ExitPlanMode` asks the user to approve a plan). The
  kit's pre-tool-use hook also denies those tools, and any removed BMad skill, in every role, with
  a reason that names `mcp__loom__ask_decider`. Two layers, because the flag is Loom's and the hook
  is the kit's, and each holds when the other is missing. — Cost if wrong: none.
- **R-j End-of-run checks.** The stop hook runs the role's check and, while it fails, blocks the
  end of the run with a reason listing what is missing, so the model fixes it. It blocks at most 3
  times per run (a counter file in the run's work tree under `.git/loom/`, which is never
  committed), then lets the run end. The same check is a command, `loom kit check`, which P05 runs
  after the run as the verdict; the hook is only the nudge. — Cost if wrong: a number.
- **R-k The refiner check**: the design and the plan exist at the brief's paths, are committed on
  the story branch, and the plan contains every criterion as its full id (`ED-12.3`, decision
  0024) followed by its text exactly as `loom_plan`'s criteria parser returns it (bold title,
  citation, Given/When/Then lines, line breaks kept); only leading indentation and trailing
  spaces are normalised. The brief carries the id and that text. — Cost if wrong: a matching rule.
- **R-l The implementer check**: the work tree is clean, the branch is pushed, an open PR
  exists for it (`gh pr view --json state,headRefName`), and the dispatch log (R-u) holds at least
  one allowed task-implementer start and one allowed task-reviewer or re-review start (decision
  0038: the first live run built its tasks without subagents). The implementer's rules say to skip the
  whole-branch final review of subagent-driven-development and finish with
  finishing-a-development-branch's "push and create a pull request" option, without enabling
  auto-merge (Loom's App does that, P07). — Cost if wrong: a review that costs tokens twice.
- **R-u The final review is blocked and every subagent start is logged** (Jann, after the spec
  draft: "Can we have it present some evidence?"). In the implementer role, the pre-tool-use hook
  watches every subagent start (the `Agent`/`Task` tool). It classifies the prompt by the
  superpowers template it was built from, by one opening phrase per template taken from the copied
  templates (decision 0039: the prompt block's first line, cut at its first `:`, `.`, `,`, `;` or
  placeholder; a prompt matches when it contains the phrase, ignoring case and line breaks):
  `subagent-driven-development/implementer-prompt.md` (task implementer),
  `task-reviewer-prompt.md` (task reviewer), `re-review-prompt.md` (re-review) and
  `requesting-code-review/code-reviewer.md` (the whole-branch final reviewer, which
  `references/final-review.md` tells the controller to use), else `other`. A final-reviewer start is
  denied with the reason "the whole-branch review is Loom's review service (P07); finish with the
  PR". Before the implementer has called the `Skill` tool with
  `loom-kit:subagent-driven-development` (recorded in `.git/loom/skills.jsonl`), every subagent
  start is denied with the reason "load the skill loom-kit:subagent-driven-development first"
  (decision 0040). Every start, allowed or denied, is appended to `.git/loom/dispatches.jsonl` (role,
  template, allowed, time; never committed). `loom kit check --role implementer` reports from it
  ("per-task reviews: 6, final review: none, 1 blocked") and fails without a task implementer or a
  per-task review in it (R-l, decision 0038), and P05 can put that line in the run
  record and the PR description: facts the hook recorded, not the model's own account. A test
  fails when a re-copied superpowers changes a template so that its opening phrase changes. —
  Cost if wrong: a phrase to update, shown by that test.
- **R-m The slicer**: BMad's PO slice workflow, on a writable copy of the planning repo (the
  brief's output folder; P05 seeds it). It writes stories with the PO's own `tickets.py` (`add`,
  `pull`), then refines each one with numbered Given/When/Then criteria (a pulled story has only a
  `Verify:` line, and a ready epic's story without criteria fails `loom plan check`, decision
  0022). It leaves the PO's `refined: false`: no person approved the criteria. Their approval is
  the decider's review of the slicing PR (umbrella §3.1 step 4), not a call per story. The stop hook first runs `loom kit keys`, which gives every new story without a `key`
  the next free key of its epic's prefix (`ED-4` → `ED-13` if `ED-12` is the highest `ED-` key in
  the project) and `origin: sliced`, then runs `loom plan check` on the output folder. Key
  assignment lives in `loom-plan`. — Cost if wrong: one module.
- **R-t The slicer runs the pinned kit's BMad runtime.** BMad v7's skills run scripts from the
  project's `_bmad/` folder (`render_skill.py`, `tickets.py`, `frontmatter.py`, `config_utils.py`),
  which `bmad setup` copies there. In the planning repo that folder is Jann's own install, of
  whatever version he last set up. `loom kit provision <dir> --kit <kit>` copies the pinned kit's
  runtime scripts into the slicer's working copy (never into the planning repo), keeping that
  copy's `_bmad/` config; the file list is what BMad's setup copies (the builder reads
  `skills/core-tools/bmad/scripts/setup.py`). P05 runs it when it seeds the copy; the TU-04.2
  sandbox uses it. Refiners and implementers use no BMad skill and need no `_bmad/`. — Cost if
  wrong: one command.
- **R-n Templates carry Loom's keys** as commented lines in the PO's `ticket-template.md`
  (`key`, `loom`, `needs`, `origin`), with one line each on what they mean, so the PO keeps
  writing them; her tools ignore them (decision 0020). The `tickets-template.toml` gains the
  optional entry key `loom`. — Cost if wrong: template lines.
- **R-o Hook shims**: superpowers' `run-hook.cmd` pattern (a polyglot that runs under `cmd` and
  `bash`), so a planning session on Windows runs them too. Each shim exits 0 at once when
  `LOOM_ROLE` is unset, and otherwise runs `loom kit hook <event>`, passing stdin through. If
  `loom` is missing in worker mode, the shim prints a deny (pre-tool-use) or a block (stop) with
  that reason, never a silent pass. — Cost if wrong: a shim.
- **R-p Fork CI**: upstream's test and lint workflows stay; workflows that publish (npm, docs
  site, releases) are deleted, the fork has no secrets for them. One new job runs
  `scripts/superpowers.sh check` (D2). Branch protection on `main` requires those checks and a
  pull request. — Cost if wrong: a workflow.
- **R-q Tagging**: after Jann merges a fork PR that changes the manifest's version, Claude creates
  the annotated tag `kit-v<version>` on the merge commit; Loom's version check (R-e) refuses a tag
  that disagrees with the manifest. — Cost if wrong: Jann tags instead; one line in the fork's
  README.
- **R-r A marketplace entry**: `.claude-plugin/marketplace.json` in the fork, so Jann can install
  the kit for his own planning sessions with `/plugin marketplace add FPGSchiba/bmad-method`. With
  his user-level superpowers also installed, both copies load under different names
  (`superpowers:` and `loom-kit:`); the README says to disable one. — Cost if wrong: one file.
- **R-s The live test** runs a refiner on a sandbox story through P03's runtime in a real container,
  with a stub `ask_decider` (stdio MCP, built with `rmcp`, test-only) that answers every question
  with "decide by the directives and record your assumption" and approves every approval. It needs
  Linux, Podman, `CLAUDE_CODE_OAUTH_TOKEN` and a network; it is
  `#[ignore = "needs a Claude login, Podman and network; spends usage; run by hand (decision 0027)"]`.
  — Cost if wrong: test code only.

## 5. Design

### 5.1 The fork

```text
FPGSchiba/bmad-method (main = upstream v7.0.0 + the kit commits)
.claude-plugin/plugin.json      # name loom-kit, version, skills paths (R-b)
.claude-plugin/marketplace.json # R-r
kit.toml                        # [upstream] bmad = "v7.0.0"; [vendor] superpowers = "v7.0.2"
vendor/superpowers/             # the copy at that tag: skills/, LICENSE (its hooks are not used)
overlay/common.md               # rules for every role
overlay/slicer.md, refiner.md, implementer.md
hooks/hooks.json                # SessionStart, PreToolUse, Stop → the shims
hooks/run-hook.cmd              # R-o
scripts/superpowers.sh          # sync | check (D2): clone <tag> --depth 1, copy, rename
                                #   `superpowers:` → `loom-kit:` in skill texts, then diff
skills/…                        # BMad, minus the removed skills (R-c), templates with Loom's keys (R-n)
README.md                       # upstream's README below a new top section (§5.2)
```

The superpowers copy takes `skills/` and `LICENSE` only. Its own session-start hook is not wired:
the kit's session-start shim does the job in worker mode, and in a planning session superpowers
loads its skills like any other plugin skills.

### 5.2 The fork's README

A new top section, above upstream's text: what the kit is (one paragraph), how Loom uses it
(roles, the brief, `loom kit`), how to install it for planning (R-r), how to pull upstream and
re-copy superpowers (deliberately, in a story of their own), how to cut a version (R-d, R-q), and
**Changes from upstream**: one line per changed path or path glob, relative to `v7.0.0`, with why.
The TU-04.1 test (§6) checks that list against the real diff.

### 5.3 The overlay rules

Each `overlay/<role>.md` stays under 8,000 characters (the hook output cap is 10,000; the
session-start hook adds the brief's summary and the version line). `common.md` says, for every
role:

- Wherever a skill says to ask your human partner, call `mcp__loom__ask_decider` with
  `kind: question`, the context, the options with their consequences, your recommendation and its
  reason. Wherever it says to get approval, call it with `kind: approval` and the document's path.
  Never end your turn with a question.
- On `escalated`: commit your notes and the question log to the story branch and end the run.
- On `returned`: revise the document with the given reasons and ask for approval again.
- The visual companion and spikes that need a human are not available.

`refiner.md`: brainstorm the story with superpowers (the short form for a small story; scope and
criteria are fixed by the story), write the design to the brief's design path, run the builder
check with a fresh subagent, get the decider's approval, then writing-plans to the brief's plan
path with every criterion copied verbatim as `<id> <text>`, the files and areas the story touches
listed at the top, and get the decider's approval. Commit both. Do not implement.

`implementer.md`: read only the story, the design, the plan, the directives and the repo.
Subagent-driven development with its per-task reviews, without its final whole-branch review.
A gap in the plan goes to `ask_decider`; a plan change it allows is committed to the plan file.
Finish with a pushed branch and a pull request, without auto-merge.

`slicer.md`: BMad's PO slice workflow on the epic in the brief, writing into the output folder
with `tickets.py`; criteria as numbered Given/When/Then lines; no `key` needed (the stop hook
assigns it); never edit files outside the epic's `tickets/` folder.

### 5.4 Crates and modules (theos-loom)

One job per module (directive 1); each names its tool or crate (directive 2).

| Crate · module | Job | Tool or crate |
|---|---|---|
| `loom-core::kit` | `Role`, `Brief` (+ `BRIEF_FORMAT`), `AskDecider`, `DeciderReply`, `WORKER_DISALLOWED_TOOLS`, the env names `LOOM_ROLE` and `LOOM_BRIEF` | `serde`, `schemars` |
| `loom-plan::paths` | expands `spec_path` / `plan_path` patterns (R-g); the new `bad-path-pattern` finding | – |
| `loom-plan::keys` | gives new stories in a tree their key and `origin: sliced` (R-m), editing only front matter | the existing front-matter split; `toml_edit`-style minimal edit of the YAML block (builder picks: a line-level insert, since the PO's front matter is flat) |
| `loom-plan::brief` | builds a `Brief` for a story from a read planning repo | – |
| `loom-run::kit` | + reads `.claude-plugin/plugin.json`, checks the version (R-e) | `serde_json` |
| `loom-run::hook` | one module per event: `session_start` (overlay + brief summary + version line), `pre_tool_use` (R-i, R-u), `stop` (R-j, dispatches to the role's check); reads the CLI's hook JSON on stdin, writes the hook JSON on stdout | `serde_json` |
| `loom-run::check` | one module per role: `refiner` (R-k), `implementer` (R-l), `slicer` (R-m); each returns a list of failures | `git` CLI, `gh` CLI, `loom-plan` |
| `loom-run` `RunSpec` | + `env` (non-secret per-run variables) and `mounts` (extra read-only mounts), for `LOOM_ROLE`, `LOOM_BRIEF` and the brief file | – |
| `loom-run::dispatch` | classifies a subagent prompt by its superpowers template; appends to and reads the dispatch log (R-u) | `serde_json` |
| `loom-run::provision` | copies the kit's BMad runtime scripts into a planning copy (R-t) | `std::fs` |
| `loom` `kit_cmd` | `loom kit hook <session-start|pre-tool-use|stop>`, `loom kit check --role <r> --brief <file> --work <dir>`, `loom kit keys <dir>`, `loom kit provision <dir> --kit <kit>`, `loom kit schemas <dir>` | `clap` |

A new hook event or role check is one module plus one line in its dispatch.

### 5.5 One refiner run, with the kit

1. P05 builds the brief with `loom-plan::brief`, mounts it read-only, sets `LOOM_ROLE=refiner` and
   `LOOM_BRIEF`, adds `WORKER_DISALLOWED_TOOLS` and `--mcp-config` for `loom`.
2. Session start: the shim calls `loom kit hook session-start`, which prints
   `overlay/common.md` + `overlay/refiner.md` from `$CLAUDE_PLUGIN_ROOT`, the brief's key, paths
   and criterion ids, and `Loom workflow kit <version>` as `additionalContext`.
3. A question or approval → `mcp__loom__ask_decider`. A call to `AskUserQuestion`, plan mode or a
   removed skill → denied by the hook with the reason (if the flag didn't already remove it).
4. The model tries to end → the stop hook runs the refiner check. Missing plan criteria, or an
   uncommitted design → blocked with the list; after 3 blocks it lets the run end.
5. P05 runs `loom kit check` itself and takes its verdict.

### 5.6 Configuration

None new in Loom's config. The kit's ref is P03's `KitRef`; `component.toml`'s `kit_version`
holds it per component (P01). Tests pin the kit in `crates/loom-run/tests/fixtures/kit.toml`
(`repository`, `version`): the fork's PR branch during development, `kit-v1.0.0` before the
implementation PR is merged.

### 5.7 Tests and CI

- **No model** in any required test. Hooks and checks are tested by feeding `loom kit hook` the
  CLI's hook JSON (fixtures taken from the hooks documentation) and asserting its output.
- **Against the pinned kit**: tests clone it through `loom-run::kit` (network, like P03's image
  pulls, decision 0014) and assert on its files. The TU-04.1 test needs the upstream history, so
  it fetches the kit without `--depth`.
- **The PO's own tool** in the TU-04.2 test: `uv run <copy>/_bmad/method/scripts/tickets.py` (the path the PO's workflow uses)
  on a sandbox planning repo fixture (`crates/loom-plan/tests/fixtures/kit-sandbox/`, with a
  minimal `_bmad/` config, provisioned from the pinned kit with `loom kit provision`). This needs
  `uv` in CI: the protected companion PR pins it in `gate/tools.toml` and installs it in the
  workflows. The implementation PR's CI stays red on that test until Jann merges the companion.
- Unit tests next to the code; behaviour tests in `crates/*/tests/`; every test that proves an AC
  carries `// AC: TU-04.x`.
- Linux-only parts: only the live test (Podman). Everything else runs on Windows too.

### 5.8 The live test

`crates/loom-run/tests/kit_live.rs`, ignored (R-s). It makes a sandbox component repo (a local
bare repo with a tiny crate) and a sandbox planning repo with one ready story of two criteria,
builds the brief, and runs a refiner through P03's runner with the pinned kit, the stub decider
and an image that carries `loom` (the test builds it from P03's test image plus the `loom` binary
of this build; the builder picks a musl build or the same base as the host). It passes when: the
stream has no `AskUserQuestion`, `EnterPlanMode` or `ExitPlanMode` call that succeeded; at least
one `mcp__loom__ask_decider` call; `loom kit check --role refiner` passes on the clone; the `Kit`
event names the kit's version. A second case runs an implementer from that design and plan and
checks that a PR-creating command ran (against a sandbox remote; the stub `gh` records it) and that
the dispatch log shows per-task reviews and no allowed final review; it also shows whether the
opening phrases matched the real prompts (R-u). Jann runs it with `cargo nextest run -p loom-run --run-ignored only -E 'binary(kit_live)'` on a Linux
box with Podman.

### 5.9 Order of the work

1. Create the fork (D6), push upstream's history to `v7.0.0` as `main`, protect `main` (D5, R-p).
2. Fork PR `feat: loom kit 1.0.0` on `feat/loom-kit`: everything of §5.1. Waits for Jann.
3. theos-loom companion PR (protected): `uv` pin and CI install. Waits for Jann.
4. theos-loom implementation PR on `phase/P04-workflow-kit`, tests pinned to the fork branch.
5. After Jann merges the fork PR: tag `kit-v1.0.0` (R-q), switch the pin, push.
6. After P04's review: Jann runs the live test (D1).

## 6. How each AC is proven

| AC | Proof |
|---|---|
| TU-04.1 | Against the pinned kit, fetched with history: `kit.toml`'s `upstream.bmad` is a stable semver tag (no pre-release) that is an ancestor of the kit's commit; every path changed between that tag and the kit is matched by a line of the README's "Changes from upstream", and every line matches a changed path. |
| TU-04.2 | (1) Every front-matter key in the kit's ticket, bug and spike templates and every entry key in `tickets-template.toml` is a property of `loom-plan`'s schema for that type, and Loom's keys are present (R-n). (2) On the sandbox planning repo, provisioned with `loom kit provision`, the kit's `tickets.py add` and `pull` write two stories into a ready epic, the test adds numbered criteria to each (standing in for the slicer's refine step), `loom kit keys` gives them keys and `origin: sliced`, and `loom plan check` reports no errors. (3) The slicer stop hook blocks on output that fails the check and passes on output that passes it. |
| TU-04.3 | The pinned kit has none of the removed skills' folders, its manifest lists none, `retired.toml` lists all six, `roster.toml` has no member for them, `bmod.toml` lists none of them and no update source in `bmod.toml` or `modules.toml` names bmad-code-org, and the `bmad` agent's routing text holds the Loom pointer. `loom kit hook pre-tool-use` denies a `Skill` call naming a removed skill in every role. |
| TU-04.4 | `loom kit hook pre-tool-use` denies `AskUserQuestion`, `EnterPlanMode` and `ExitPlanMode` in every role, with a reason naming `mcp__loom__ask_decider`, and stays silent without a role; `WORKER_DISALLOWED_TOOLS` holds the three; `session-start` emits `common.md` and the role's file, under 10,000 characters, and `common.md` routes questions (`kind: question`) and approvals (`kind: approval`) to the tool; the kit's shims, run with `bash` and without `LOOM_ROLE`, exit 0 with no output; with `LOOM_ROLE` and no `loom`, they deny or block. |
| TU-04.5 | The pinned kit's manifest has a semver version equal to its tag's; `Kit::prepare` reads it and refuses a `kit-v*` ref whose manifest disagrees; a run's `Kit` event carries `kit_version`; `session-start` prints it. |
| TU-04.6 | `loom kit check --role refiner` passes on a fixture work tree with the design and plan at the default paths and at custom `spec_path`/`plan_path` patterns, with every criterion verbatim; it fails, naming the gap, for a missing file, an uncommitted file, a missing criterion and a paraphrased one. `--role implementer` passes with a pushed branch, an open PR (a fake `gh`) and a dispatch log with a task implementer and a per-task review, and fails without any one of them (decision 0038). In the implementer role the pre-tool-use hook denies every subagent start until the `Skill` tool has loaded `loom-kit:subagent-driven-development` (decision 0040), denies a subagent start built from the copied `code-reviewer.md`, allows ones built from the task templates, and logs each; the check reports the counts from the log; every template's opening phrase matches the pinned kit's copy (decision 0039). `implementer.md` says to skip the final whole-branch review and to finish with a PR; the refiner's stop hook blocks on a failing check. |

## 7. Interfaces other phases use

- **P05**: `loom-plan::brief` to build the brief; `RunSpec.env` and `.mounts` to pass it;
  `WORKER_DISALLOWED_TOOLS`; `loom kit check` as the verdict after a run; `loom kit keys` and
  `loom plan check` on slicer output before the PR; `AskDecider` / `DeciderReply` for its
  `ask_decider` server and the stand-in. P05's worker image must contain `loom`, `uv`, `gh`, `git`
  and the CLI. **P05 must decide how `ask_decider` reaches Loom from inside the container**: P03's
  network blocks the home LAN. A Unix socket mounted into the container, with a stdio MCP shim in
  the image, is the expected way.
- **P11**: `DeciderReply.outcome` `escalated` and `returned`; the refiner rules for checkpoints.
- **P14**: the `Kit` event's `kit_version` in the activity log.
- **P07**: auto-merge of the implementer's PR.

## 8. Risks

- **Hook denies under `--dangerously-skip-permissions`.** The docs say a hook's deny stays a deny
  in every permission mode, but no run here has shown it (this session's login can't load the
  kit). Two layers (R-i) cover it; the live test shows it.
- **Nested skill folders.** The docs describe them; duplicate names inside one plugin aren't
  described. superpowers and BMad share no skill names at these tags (checked when copying: the
  sync script fails on a clash).
- **`tickets.py` in a sandbox.** It reads `_bmad/` config, `frontmatter.py` and `config_utils.py`.
  The plan verifies the minimal `_bmad/` config it needs before writing the test, and the file list
  `loom kit provision` copies.
- **Two repos in one phase.** The fork PR waits for Jann, and the implementation PR's last pin
  waits for that. The plan orders the work so nothing waits idle.
- **A paraphrased final-review prompt.** The controller fills the template, and could rewrite it
  so that its opening phrase no longer matches. The log then shows it as `other`, and the check reports every `other`
  reviewer-like start, so it is visible, not silent. The live test shows how real prompts match.
- **Upstream v7.0.0 is hours old.** A v7.0.1 may follow soon; pulling it is a later story.

## 9. Left to the builder

- The exact wording of the overlay files, inside §5.3's rules and size.
- The JSON field names of the hook input fixtures, taken from the hooks documentation.
- How `loom-plan::keys` inserts the two keys into the front matter (a line insert is enough).
- The live test's image build.
- Where in the `bmad` agent's files the Loom pointer goes (routing and help), after reading v7.
