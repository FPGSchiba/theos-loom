# The repo contract

Status: approved by Jann with phase P06's spec · 1 Dec 2026. Binding. Changing this file needs Jann's
approval. It details the umbrella's §6.2 and ranks right below the umbrella, above phase specs
(umbrella, precedence); where the two differ, the umbrella wins and this file is fixed.

Every component repo meets these rules before it is onboarded, and keeps meeting them afterwards.
`loom audit <repo>` checks R1–R12 on the default branch and the repo's GitHub settings. The
`loom-contract` check, which Loom's service computes and the Loom GitHub App posts, checks R4–R8 on
every pull request. `loom-gate` implements exactly what this file says; a rule's **Check** part is
what the code does, and its **Fails when** list is what the tests prove, case by case.

## 0. Terms and inputs

- **The repo** is a component's repository; its **default branch** is the one `component.toml`
  names. The audit reads the default branch head. The contract reads a pull request: its **base**
  (the base branch head it is judged against), its **head**, and their **merge base**.
- **Changed paths** of a PR: every path that differs between the merge base and the head,
  repo-relative with `/`; a rename counts as a deletion and an addition.
- **The `.loom/` files** are read from the commit being judged: the default branch head for the
  audit, the **base** for the contract, so a PR is never judged by rules it changes itself.
- **Globs** use `/` and match against repo-relative paths: `*` stays inside a folder, `**` crosses
  folders. A protected-path glob matches whatever the case; every other glob matches exactly.
- **A Loom PR** is a PR that a Loom run opened, as Loom's own run records say. The author is no
  evidence: Loom's PRs and Jann's own both carry Jann's identity. Every other PR is **Jann's**.
- **The story of a PR** is the story of the run behind it; Jann's PRs have none.
- **Approval** means Jann approved the PR's current head in Loom (`loom-approval`, umbrella R5).
  An approval given for an earlier head doesn't count.
- **Declared checks** are the `[[check]]` entries of `.loom/checks.toml`.
- **The Loom checks** are `loom-contract`, `loom-review` and `loom-approval`.
- Every rule gives one result: **pass**, **fail** with reasons, or **not applicable** with its
  reason. A reason names the file, key, line, setting or commit it is about, and what was expected.

## 1. The `.loom/` files

All are TOML parsed strictly: an unknown key is an error that names the file and the key. A file
that can't be parsed fails the rule that reads it.

### 1.1 `.loom/checks.toml`

```toml
format = 1                      # optional in this file; absent means 1

[[check]]
name = "test"                   # the CI job and required status check of that name
command = "cargo xtask gate --only test"   # runs it locally with the same verdict as CI
parts = ["test"]                # optional, free list; Loom doesn't read it
roles = ["secrets"]             # optional: "secrets", "software-renderer"

[[scheduled]]                   # hardware-bound tests, outside the required checks (R12)
name = "gpu"
command = "cargo nextest run --run-ignored only -E 'test(/gpu_/)'"
hardware = "gpu"
```

Check names are unique across `[[check]]` and `[[scheduled]]`, non-empty, and none is one of the
Loom checks. Commands are non-empty.

### 1.2 `.loom/protected.toml`

```toml
format = 1                      # optional; absent means 1
protected = ["CLAUDE.md", ".loom/**", ".github/**"]   # globs, case-insensitive
except = ["docs/plans/**"]      # optional; exact globs, case-sensitive
[[tables]]                      # optional: a table inside an otherwise unprotected file
file = "Cargo.toml"
table = "workspace.lints"       # dotted path; touched when the parsed table differs
```

A path is protected when a `protected` glob matches it and no `except` glob does. A PR touches a
`[[tables]]` entry when the parsed table differs between the merge base and the head (a missing
table and an empty one differ).

### 1.3 `.loom/weakening/`

- Any number of `*.yml` files, each one or more **ast-grep rules** in ast-grep's own format
  (`id`, `language`, `rule`, `constraints`, `utils`, `message`, `note`, `files`, `ignores`,
  `metadata`; see <https://ast-grep.github.io/reference/yaml>). Each rule carries
  `metadata.loom-ratchet`: `no-more` (a weakening pattern, such as a skipped test) or `no-fewer`
  (a pattern that must not disappear, such as a test). `fix` and `rewriters` are ignored.
- An optional `loom.toml`:

```toml
format = 1
disable = ["ts-skip"]           # ids of Loom's built-in rules this repo turns off

[[threshold]]
file = "gate/thresholds.toml"   # TOML, JSON or YAML, by extension
pointer = "/floor/loom-core"    # RFC 6901 JSON Pointer into the parsed file
weaker = "lower"                # "lower" or "higher": which way is weaker
```

Loom's built-in rules (Rust and TypeScript, §R6) apply to every repo unless disabled here. The
folder is a protected path by R5, so adding, changing or disabling a rule waits for Jann.

## 2. The rules

### R1 README and agent instructions

A README for people and a `CLAUDE.md` for agents, which holds the repo's commands, conventions and
directives or points to them.

**Check (audit):** a file `README.md` or `README` at the root, not empty after trimming; a file
`CLAUDE.md` at the root, not empty after trimming, that contains the `command` of every declared
check as written in `.loom/checks.toml`.

**Fails when:**
1. there is no README at the root, or it is empty;
2. there is no `CLAUDE.md` at the root, or it is empty;
3. `CLAUDE.md` doesn't contain the command of a declared check (named in the reason).

### R2 Declared checks

`.loom/checks.toml` lists every check and the command that runs it locally with the same verdict
as CI. A repo without declared checks can't be onboarded.

**Check (audit):** `.loom/checks.toml` exists and parses (§1.1), has at least one `[[check]]`, and
every declared check has a check run of that name on the default branch head commit (any
conclusion; R11 judges the conclusions).

**Fails when:**
1. the file is missing or doesn't parse (the parse error is the reason);
2. it declares no `[[check]]`;
3. two checks share a name, a name is empty or is one of the Loom checks, or a command is empty;
4. a declared check has no check run on the default branch head (a check CI no longer runs).

### R3 Required checks

Branch protection on the default branch requires every declared check and the three Loom checks,
the Loom checks pinned to the Loom GitHub App; squash merge only, linear history, branches up to
date before merging, no direct, force or delete pushes.

**Check (audit):** read through the App: the repository's settings, the rules in force on the
default branch (rulesets) and its classic branch protection, merged into one view. Then:

- required status checks include every declared check, and each of the Loom checks with the Loom
  App as its required source (the App's id as the integration id);
- branches must be up to date before merging (strict status checks);
- pull requests are required, so nothing reaches the branch without one (no direct pushes);
- force pushes and deletion are blocked;
- linear history is required;
- the repository allows squash merges and allows neither merge commits nor rebase merges (and a
  ruleset that restricts merge methods allows only squash);
- the protection applies to administrators too: no bypass actors on a ruleset, `enforce_admins`
  on classic protection.

**Fails when** (each a separate reason):
1. no protection at all on the default branch;
2. a declared check isn't required;
3. a Loom check isn't required, or is required without the Loom App as its source;
4. strict status checks are off;
5. pull requests aren't required;
6. force pushes or deletion are allowed;
7. linear history isn't required;
8. merge commits or rebase merges are allowed, or squash isn't;
9. administrators or other actors can bypass the protection.

This is the rule that GitHub settings drift fails. Only Jann can repair it, in GitHub.

### R4 Tests prove ACs

Every acceptance criterion of a story has at least one test (or, for a documentation-only story, a
check) tagged `AC: <id>`. No tag names an unknown criterion.

**Tags.** A tag is a comment on the line directly above a test (or a check), after `//` or `#`:
`// AC: ED-12.3` or several, `// AC: ED-12.3, ED-12.4`. A criterion id is a story's key and its
number (`ED-12.3`) or an epic's key and requirement line (`ED-4.R2`) (umbrella §2.1). Tags are
searched in every file git tracks, outside `.git`; binary files are skipped.

**Check (contract):** for a Loom PR, every criterion of its story has at least one tag in the
head's tracked files; every tag in a changed file at the head names a criterion of a story or epic
of the project. For Jann's PRs: not applicable, "no story" (the second half still applies: an
unknown id in a changed file fails).

**Check (audit):** every tag in the repo names a known criterion of the project, and every
criterion of a story of this component whose state is `merged` has at least one tag.

**Fails when:**
1. (contract) a criterion of the PR's story has no tag (the criterion's id and text are named);
2. (contract) a tag in a changed file names an id that is no criterion of the project;
3. (contract) the run record names a story the planning repo doesn't have;
4. (audit) a tag names an unknown criterion;
5. (audit) a criterion of a merged story has no tag.

### R5 Protected paths

The paths in `.loom/protected.toml` (the gate configuration, CI workflows, `.loom/`, agent
instructions, lint, toolchain and dependency policy files) wait for Jann. Labels are only a hint;
the gate is the approval.

**Check (audit):** `.loom/protected.toml` exists and parses (§1.2), and its protected set covers
`.loom/**`, `CLAUDE.md`, `.github/**`, and every one of these files that exists anywhere in the
repo: `rust-toolchain`, `rust-toolchain.toml`, `deny.toml`, `clippy.toml`, `.clippy.toml`,
`rustfmt.toml`, `.rustfmt.toml`, `.cargo/config.toml`, `eslint.config.*`, `tsconfig*.json`,
`.gitleaks.toml`, `.gitleaksignore`, and the `[workspace.lints]` table (as a `[[tables]]` entry or
by protecting the whole `Cargo.toml`) when the root `Cargo.toml` has one.

**Check (contract):** when a changed path is protected (or a `[[tables]]` entry is touched), the PR
fails until it has Jann's approval for its head.

**Fails when:**
1. (audit) the file is missing or doesn't parse;
2. (audit) a required path above exists and isn't protected (the path is named);
3. (contract) the PR changes a protected path, or touches a protected table, without approval (the
   paths are named).

### R6 No weakening

`loom-contract` fails when a PR deletes a test without Jann's approval, skips a test, lowers a
threshold, adds a lint exception without a reason, or edits a protected path without his approval.

**Built-in rules** (ids in brackets; ast-grep rules shipped with Loom):

- Rust: `#[ignore]` without a reason [`rust-ignore-without-reason`], `#[allow(…)]` or
  `#![allow(…)]` [`rust-allow`], `#[expect(…)]` without `reason` [`rust-expect-without-reason`]
  (all `no-more`); functions marked `#[test]` or `#[tokio::test]` [`rust-test`] (`no-fewer`).
- TypeScript and TSX: an `eslint-disable` comment of any form [`ts-eslint-disable`]; `.skip(` or
  `.only(` on `it`, `test` or `describe` [`ts-skip`, `ts-only`] (all `no-more`); calls of `it(…)`
  or `test(…)` [`ts-test`] (`no-fewer`).

**Check (contract):** with the rules of the base (§1.3): for each enabled ast-grep rule, count its
matches over the changed paths it selects (its `language`, `files` and `ignores`), at the merge base
and at the head, as a total over those paths. A `no-more` rule fails when the head's total is
higher. A `no-fewer` rule fails when it is lower and the PR has no approval, unless the PR is an
**exact revert**: its change (`git diff <merge base>..<head>`) is byte-equal to the inverse of one
commit `C` reachable from the base (`git diff C..C^`), where `C` is named by the PR's `This reverts
commit <sha>` line; such a PR may take back the tests `C` added (decision 0055). For each threshold,
the value at the pointer moved the `weaker` way, or the pointer resolved at the merge base and
doesn't at the head. A protected path changed without approval fails R6 as well, with R5's reason.

**Check (audit):** every `*.yml` file in `.loom/weakening/` parses as ast-grep rules with a valid
`metadata.loom-ratchet`; every language they name is one Loom supports; `loom.toml` parses, its
`disable` ids are built-in rule ids, and every threshold's file exists and its pointer resolves to a
number.

**Fails when:**
1. (contract) a `no-more` rule matches more often at the head (the rule, its message and the added
   matches are named);
2. (contract) a `no-fewer` rule matches less often at the head, there is no approval, and the PR
   is not an exact revert;
3. (contract) a threshold moved the weaker way, or its pointer no longer resolves;
4. (contract) a protected path changed without approval;
5. (audit) a weakening file doesn't parse, lacks `loom-ratchet`, or names an unsupported language;
6. (audit) `disable` names an unknown rule id;
7. (audit) a threshold's file is missing or its pointer doesn't resolve to a number.

### R7 Forbidden paths

`component.toml` may list paths no agent may change. A Loom PR that touches them fails. Jann's own
PRs are not affected.

**Check (contract):** for a Loom PR, no changed path matches a `forbidden_paths` glob of the
component's `component.toml` (from the planning repo's `main`). For Jann's PRs: not applicable.

**Check (audit):** every `forbidden_paths` glob compiles and matches at least one path git tracks
on the default branch (a glob that matches nothing is most likely a typo).

**Fails when:**
1. (contract) a Loom PR changes a forbidden path (the path and the glob are named);
2. (audit) a forbidden glob doesn't compile or matches nothing.

### R8 Conventional Commits

PR titles and commit messages are Conventional Commits. A Loom PR's commits and body carry the
trailers that name its story and run.

**Check (contract):** the PR title, and the message of every commit between the merge base and the
head except merge commits (a commit with more than one parent, such as GitHub's "Update branch"),
parse as Conventional Commits (`git-conventional`). For a Loom PR, every such commit and the PR body
carry `Loom-Story: <key>` and `Loom-Run: <run id>`: the story key is the run record's, and the run
id is a run id (a UUID) of one of the runs the run record lists for that story (a story PR holds
commits of several runs: the refiner's, the implementer's, a retry's).

**Check (audit):** the last 50 commits of the default branch (fewer if the branch has fewer) are
Conventional Commits.

**Fails when:**
1. (contract) the title isn't a Conventional Commit;
2. (contract) a commit message isn't one (the commit is named);
3. (contract) a commit or the body of a Loom PR lacks a trailer, a `Loom-Run` isn't a run id, or a
   trailer names another story than the run record or a run that isn't one of its runs;
4. (audit) a recent default-branch commit isn't a Conventional Commit.

### R9 Reproducible

The toolchain is pinned, the lockfile is committed, builds run locked.

**Check (audit),** per ecosystem the repo has:

- Rust (a root `Cargo.toml`): a `rust-toolchain.toml` or `rust-toolchain` whose channel is a version
  (`1.99.1`), not `stable`, `beta` or `nightly`; `Cargo.lock` tracked by git.
- Node (a `package.json` anywhere outside `node_modules`): next to it, or in a parent, a tracked
  lockfile (`pnpm-lock.yaml`, `package-lock.json` or `yarn.lock`); the `packageManager` field set
  to an exact version; Node pinned exactly by `.nvmrc`, `.node-version` or `engines.node`.

A repo with neither ecosystem passes with the note "no known ecosystem". That builds run locked
(`--locked` and its equivalents) is part of the declared checks (R2) and the review, not of this
check.

**Fails when:**
1. a Rust repo has no toolchain file, or its channel isn't a version;
2. a Rust repo's `Cargo.lock` isn't tracked;
3. a Node package has no tracked lockfile;
4. `packageManager` is missing or not an exact version;
5. Node isn't pinned exactly.

### R10 Secrets

No secrets in the repo, and a secret scan runs in CI.

**Check (audit):** a declared check carries `roles = ["secrets"]`; and gitleaks, the version Loom
pins, finds nothing in the default branch's tree, with the repo's own `.gitleaks.toml` and
`.gitleaksignore` if present. A finding is reported by rule, file, line and commit, never with the
secret.

**Fails when:**
1. no declared check has the role `secrets`;
2. gitleaks finds a secret.

### R11 Main stays green

When the default branch turns red after a merge, Loom pauses the component and opens a revert (or a
fix) (P07, TU-07.4).

**Check (audit):** on the default branch head commit, every declared check's latest check run has
concluded `success` (or `neutral` or `skipped`). A run still in progress is reported, not failed.

**Fails when:**
1. a declared check's latest run on the head concluded `failure`, `timed_out`, `cancelled` or
   `action_required` (the check and the run's link are named).

### R12 Hardware-bound tests

Tests that need a GPU or another device are tagged, left out of the required checks, and run on a
schedule where the hardware exists. `wgpu` code gets a software-adapter test path inside the
required checks.

**Check (audit):** applies when the repo's `Cargo.lock` has a package named `wgpu`; otherwise not
applicable, "no `wgpu`". Then: `.loom/checks.toml` has a `[[scheduled]]` entry with
`hardware = "gpu"`; it has a declared (required) check with `roles = ["software-renderer"]`; and at
least one Rust function whose name has a `gpu_` segment exists (Rust: `gpu_` at the start of the
name or after `_`).

**Fails when:**
1. a `wgpu` repo has no scheduled `gpu` entry;
2. it has no required check with the role `software-renderer`;
3. it has no `gpu_` test.

## 3. Drift

The nightly audit runs every rule. Any failing rule is drift: Loom pauses the component with the
failing rules as the cause, and pushes a compliance story to the planning repo, one for rules a
worker can repair in the repo and, for R3, one for Jann, who repairs settings in GitHub. The pause
lets the component's compliance stories run, nothing else. When an audit passes again (after a
merge to the component, and nightly) the pause clears itself and Loom closes the stories it opened
(decisions 0034, 0035).
