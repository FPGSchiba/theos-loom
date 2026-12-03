# P06 · Repo contract and audit — phase spec

Status: approved by Jann (decider approval, trial step 1) · 1 Dec 2026
Source: `docs/specs/00-umbrella.md` §9 P06, with §6 (quality gates and the repo contract), §3.2
(who writes what), T4a, T5, T6, T11 and T12. Scope and acceptance criteria come from there; this
spec decides how. The rules themselves are defined in `docs/repo-contract.md`, written with this
spec and approved with it.

## 1. Goal

After P06, Loom can tell whether a component repo meets its contract, and whether a PR keeps it:

- `docs/repo-contract.md` defines R1–R12 so that each is a check a machine can run;
- `loom audit <repo>` checks a repo against R1–R12 and says, per rule, pass or fail and why;
- `loom contract` computes the `loom-contract` check of a PR (R4–R8) and posts it through the Loom
  GitHub App;
- a nightly audit finds drift, pauses the component and pushes a compliance story to the planning
  repo; the pause clears itself when an audit passes again.

What P06 does not do: run the check on every PR by itself (P07's merge pipeline polls PRs and calls
P06), pin the checks to the App in branch protection (P07, TU-07.2), approve protected PRs (P07's
`loom-approval`), know which PRs Loom made (P05's run records), or onboard a component (P18).
Where P06 needs those, it uses a narrow interface with a fake in its tests (decision 0033).

## 2. Acceptance criteria (verbatim from the umbrella)

**TU-06 Contract**
- TU-06.1 `docs/repo-contract.md` defines R1–R12 in testable detail.
- TU-06.2 `loom audit <repo>` checks each rule and reports pass or fail with the reason. Each
  rule has a test with a passing and a failing fixture repo.
- TU-06.3 The `loom-contract` check, computed by Loom's service and posted by the App, fails a PR for each violation of R4, R5, R6,
  R7 and R8. Each case is tested.
- TU-06.4 The nightly audit detects drift in branch protection and checks, pauses the component,
  and creates a compliance story.

## 3. Scope

**In:**

- `docs/repo-contract.md` (protected; in the spec PR with this file).
- `loom-gate`: the repo model (a checkout at a commit plus GitHub facts), the `.loom/` file
  formats, the audit rules R1–R12, the contract rules R4–R8, the weakening engine (ast-grep rules
  as ratchets, thresholds), the report, and the interfaces to later phases.
- The Loom GitHub App client: authentication as the App, reading branch protection and repo
  settings, reading a PR, posting `loom-contract`. A live test against a sandbox repo, run by hand.
  A step-by-step setup guide for the App in `crates/loom-gate/README.md`.
- The component state: a pause with causes, as events in PostgreSQL (`loom-core`, `loom-store`),
  mirrored to `_state/<component>/component.toml` (`loom-plan`, the `loom` state sync).
- Compliance stories: written by Loom, pushed straight to the planning repo's `main` as new files
  in `components/<component>/backlog/` (decision 0035), through P02's state sync.
- The nightly audit task and the re-audit of drift-paused components (library tasks in `loom`; P05's
  server starts them).
- CLI: `loom audit <repo>` and `loom contract <repo> <pr> [--post]`.
- `loom-plan`: `origin: compliance`, the component mirror file, its JSON schema.
- Umbrella edits (protected, in the spec PR): §3.2 the push exception for compliance stories, §2.1
  `origin: compliance`, §6.2 R6 wording, §6.3, §11 automatic repair (decisions 0035, 0036).
- A protected companion PR (§5.12) for theos-loom's own `.loom/` files.

**Out:** the merge pipeline and when `loom-contract` is computed (P07); pinning checks to the App
and the spoofing test (TU-07.2); `loom-review` and `loom-approval` (P07); R11's revert (P07,
TU-07.4); run records (P05); deciding when a story starts (P05, P08: they call P06's
`may_start`); Jann's own pause and resume controls (P16); onboarding (P18); automatic repair of
drift (umbrella §11); moving theos-loom's own `xtask` gate onto `loom-gate` (when Loom onboards
itself, stage 2).

**Order.** P06 builds on `main` as it is: P01's `loom-plan`, P02's store and state sync, P03's git
runner. It doesn't wait for P05 (decision 0033). The spec PR (this file, `docs/repo-contract.md`,
the decisions and the umbrella edits) merges first; the companion PR (§5.12) before the
implementation PR.

## 4. Decisions

### 4.1 Decided by Jann (refinement, 1 Dec 2026)

| # | Decision | Record |
|---|---|---|
| D1 | P06 builds every rule and connects to what later phases bring through narrow interfaces with in-memory fakes. The Loom GitHub App is built for real now: Jann creates it, P06 authenticates as it, posts `loom-contract` and reads branch protection with it, proven by a live test he runs by hand. The implementation ships clear setup instructions for the App. | 0033 |
| D2 | A component has a pause state of its own. A pause carries its cause; a component runs only when no pause is left. A drift pause clears itself when an audit passes (after a merge to the paused component, and nightly). A drift pause lets the component's compliance stories run. | 0034 |
| D3 | Loom pushes compliance stories straight to the planning repo's `main`, as new files in the component's `backlog/`, `loom: ready` and `origin: compliance`; a story only Jann can carry out (GitHub settings) is pushed as a draft. Loom never changes an existing file of Jann's. Automatic repair of drift is recorded as later work (umbrella §11). Built in P06. | 0035 |
| D4 | R6's weakening rules are data: ast-grep's own YAML rule format, applied as ratchets (a match count may not move the weak way between base and head); thresholds as a file, a JSON Pointer and the weak direction. Loom ships packs for Rust and TypeScript; a repo adds or disables rules in `.loom/weakening/`, read from the PR's base. A PR with fewer tests passes only with Jann's approval. | 0036 |
| D5 | The audit and the contract read a repo through git (a clone per component, T5); the GitHub API only for what git can't see: settings, branch protection, the PR's title and body, check runs, posting. Jann accepted the calls R-a to R-h below as proposed. | 0037 |

### 4.2 Claude's calls (Rulings, for Jann to check)

Accepted by Jann in the refinement conversation:

- **R-a One module per rule, one registration line.** Audit rules see a repo at a commit plus its
  GitHub facts; contract rules see a PR. — Directive 1. — Cost: none.
- **R-b Theos-loom's `.loom/` formats are kept.** `.loom/protected.toml` (`protected`, `except`,
  `[[tables]]`) and `.loom/checks.toml` (`[[check]]` `name`, `command`, `parts`) are the formats;
  P06 adds keys to them (§5.3) and never renames one. — The checks.toml comment already says P06
  owns the format; theos-loom stays valid. — Cost: none.
- **R-c Theos-loom's `xtask` stays.** `loom-gate` doesn't depend on `xtask` and `xtask` doesn't
  depend on `loom-gate`. Both use the same crates (`git-conventional`, `globset`). — `xtask` is the
  protected gate of this repo; moving it is the job of Loom onboarding itself. — Cost: two
  implementations of the tag scan and the protected-path match until then.
- **R-d `loom audit` of theos-loom fails R3 until P07** pins the App's checks, and the report says
  so. It may fail other rules too (R1 if `CLAUDE.md` doesn't hold every check command); those are
  repaired when Loom onboards itself, not in P06. — Truthful; P06 builds the audit, it doesn't
  onboard theos-loom. — Cost: none.
- **R-e R4 on a PR without a Loom run reports "no story" and passes.** R5, R6 and R8 still apply;
  R7 never applies to Jann's PRs (umbrella R7). — Jann's own PRs have no story to trace. — Cost: a
  PR of Jann's isn't traced, as today.
- **R-f `loom contract <repo> <pr> [--post]`** computes the check and posts it only with
  `--post`. P07 calls the same library function from its polling. — Cost: none.
- **R-g The audit runs nightly at a configured time, and again after a merge to a drift-paused
  component.** — Decision 0034. — Cost: none.
- **R-h The contract document, the decisions and the umbrella edits go in the spec PR**, which
  waits for Jann; the implementation codes against the approved contract. — They are protected
  paths (hard rule 3). — Cost: none.

Made while writing this spec:

- **R-i The tag syntax is gate.md §4's**: a comment `AC: <id>[, <id>…]` on the line directly above
  a test, after `//` or `#`. Found with a regular expression over the files git tracks. — It is
  Loom's own one-line format, not a format with a real parser (directive 2); the regex is the
  format. — Cost: none.
- **R-j The ratchet compares totals over the changed files, per rule**, not per file. — A test
  moved from one file to another must not count as deleted and added. — Cost if wrong: a deletion
  hidden by an addition of the same pattern elsewhere in the same PR passes; the reviewer sees it
  (directive 4).
- **R-k Loom's trailers are `Loom-Story: <key>` and `Loom-Run: <run id>`**, on every commit of a
  PR Loom made, and in the PR body. R8 checks them against the run record (P05's `RunLookup`): the
  story key must be the record's, the run id one of the story's runs (`RunRecord { story, runs:
  Vec<RunId> }`, decision 0042). Merge commits are skipped (decision 0041). —
  R8 says "trailers that name the story and run"; prefixed names don't collide with a repo's own
  trailers. — Cost: P05's worker brief must write them (one line in P05's spec).
- **R-l Drift is any failing rule of the nightly audit.** One drift pause per component, with the
  failing rules listed in its cause; a later audit that fails differently updates the list, it
  doesn't stack pauses. — TU-06.4 names branch protection and checks; a failing R1 or R9 is drift
  too, and a compliance story repairs it the same way. — Cost if wrong: a component is paused for
  a rule Jann considers cosmetic; he disables that rule's check in `.loom/` with an approved PR.
- **R-m Settings drift and file drift get separate stories.** R3 (branch protection, repo settings)
  can only be fixed in GitHub by Jann: a draft story with what to change. Every other failing rule
  is fixed in the repo: a `ready` story a worker builds. — Decision 0035. — Cost: none.
- **R-n The compliance story's key** uses the prefix most used by the component's existing keys
  (the editor's `CE`), else the component id in capitals without other characters, and the
  smallest number above every key with that prefix in the project. — Keys are unique per project
  (decision 0024); `component.toml` has no prefix field, and adding one is a P01 format change for
  one use. — Cost if wrong: Jann renames the key; `loom plan check` catches a clash.
- **R-o At most one open compliance story per component and kind.** A story is open until the
  audit passes or the story reaches a final state (`merged`, or dropped). A drift that changes while
  its story is open doesn't push a second story; the open one keeps its criteria (the pause cause
  lists the current rules). When a story's PR has merged and the audit still fails (a partial fix,
  or another rule failing now), the story is closed and the next failing audit pushes a new one, so
  a paused component always has something to run. — No pile of stories after a week of nights, and
  no dead end. — Cost: the story may list a rule that has since passed; its criterion then passes
  at once. (Builder check.)
- **R-p An open story Loom pushed is dropped by Loom when the audit passes**, by setting
  `status: dropped` in it, only while the file is byte-for-byte what Loom pushed (same blob id),
  and, for a `files` story, only while no run has started on it (its state is still `queued` or it
  has none). Once Jann has edited it, it is his (umbrella §3.2) and Loom leaves it; a `files` story
  with a run under way finishes the normal way. — An audit can pass without the story (Jann
  repaired it himself); a `ready` story left behind would start a run with nothing to do. —
  Cost: none. (Builder check; it widens decision 0035's "settings story" to both kinds.)
- **R-q GitHub through `octocrab`** with its GitHub App authentication (JWT and installation
  tokens). — Directive 2: the well-known crate; no hand-written JWT signing. T5 allows the REST
  API. — Cost if wrong: see §8 risk 2.
- **R-r The App's private key** is read from a file whose path is in `LOOM_GITHUB_APP_KEY_FILE`,
  the App id from `LOOM_GITHUB_APP_ID` (T8: the server's environment). It is never logged, never
  copied into a container, never in CI. — Cost: none.
- **R-s Secret scan in the audit uses gitleaks**, the tool theos-loom's gate already pins, over the
  tree of the default branch, plus R10's declared check. — Directive 2. — Cost: gitleaks on the
  server (P19 installs it), and in CI's `test` and `coverage` jobs (§5.12), so R10's tests run the
  real tool. The failing fixture's fake secret is put together at test time from pieces, so no
  commit of theos-loom ever holds it and no `.gitleaksignore` entry is needed. (Builder check.)
- **R-t The clones the audit and contract use are Loom's own**, one per component under the
  server's data directory, fetched before each use. No other part of Loom writes them. — Same
  reasoning as P02's R-o. — Cost: disk for one more clone per component.
- **R-u The live test is ignored by default**, with
  `#[ignore = "needs the Loom GitHub App, its key and a sandbox repo; run by hand (decision 0033)"]`,
  like P04's kit test. — It needs Jann's secrets and network. — Cost: TU-06.3's real posting is
  proven only when Jann runs it; the fake proves every rule case in CI.
- **R-v No config file in P06.** The library takes plain structs (`AuditConfig` with
  `nightly_at`, default `03:00` UTC, and `paused_poll`, default 5 min; `GateConfig` with the
  planning repo path, the data directory for the clones and the App's id and key file), like P02's
  `SyncConfig`. The CLI fills them from flags (`--plan`, `--data-dir`) and the environment (R-r).
  P05's server config fills them later. — No server exists to own a config file yet; P05 defines
  it once. — Cost: none. (Builder check.)
- **R-w R6 counts at the merge base and the head**, never at the base branch head: the PR's own
  change is what's judged. The `.loom/` files are still read from the base (§5.3). — A PR behind
  its base branch would otherwise be blamed for the base's changes. — Cost: none. (Builder check;
  the umbrella's R6 says "before and after the PR".)

## 5. Design

### 5.1 Crates and modules

| Crate | What P06 adds |
|---|---|
| `loom-core` | `component` module: `ComponentStatus` (`Active`, `Paused { causes }`), `PauseCause` (`Drift { rules }`, `Jann`, `RedMain`; the last two used by P16 and P07), `may_start(status, origin) -> bool` |
| `loom-plan` | `Origin::Compliance`; `ComponentMirror` (`_state/<component>/component.toml`) with parse, render, JSON schema; `loom plan check` accepts it |
| `loom-store` | migration `0003_component.sql`: `component_events`, `component_state`, `compliance_stories`; `ComponentStore` (pause, clear, read, verify, compliance story records) |
| `loom-gate` | everything of §5.2–§5.9; the App client of §5.10 |
| `loom` | `loom audit`, `loom contract`; `audit_task` (nightly and after-merge audits, drift handling); the state sync's render gains component mirrors and compliance story files (§5.11) |

`loom-gate`'s modules:

```text
loom-gate/src/
  lib.rs
  repo/          Checkout (a commit of a Loom-owned clone, read through git), GitFacts, GithubFacts
  config/        checks.rs, protected.rs, weakening.rs, thresholds.rs  (.loom/ formats, §5.3)
  rules/
    mod.rs       Rule traits, the two registries (one line per rule)
    audit/       r01_readme.rs … r12_hardware.rs           (one module per rule)
    contract/    r04_ac_trace.rs … r08_commit_form.rs      (one module per rule)
  weakening/     packs (built-in Rust and TypeScript YAML), ratchet.rs, thresholds.rs
  tags.rs        AC tag scan (R-i)
  report.rs      RuleResult, Report, table and JSON output, check-run text
  ports.rs       RunLookup, ApprovalLookup, CheckPoster, GithubReader (+ fakes behind a
                 `testing` feature)
  github/        the App client (octocrab): auth, settings, rules, PRs, check runs
```

### 5.2 The report

Every rule returns a `RuleResult`: rule id (`R1`…`R12`), verdict `Pass`, `Fail` or `NotApplicable`,
and reasons. A fail reason names the file, key, line, setting or commit it is about, and what was
expected. `Report` holds the results in rule order; it renders as a plain table (the CLI), as JSON
(`--json`), and as the check run's title and Markdown summary (the App). The overall verdict fails
when any result fails. `NotApplicable` always carries its reason (R4 "no story", R12 "no `wgpu`").

### 5.3 The `.loom/` files of a component repo

All read from the commit being judged: the default branch head for the audit, the PR's **base**
for the contract, so a PR can't loosen the rules it is judged by. Parsed with `toml` and `serde`;
unknown keys are errors naming file and key (as P01). Every format carries `format = 1` except the
two theos-loom already has, where a missing `format` means 1 (R-b).

- **`checks.toml`**: `[[check]]` `name`, `command`, optional `parts` (free list, theos-loom's),
  optional `roles` (`["secrets"]`, `["software-renderer"]`); `[[scheduled]]` `name`, `command`,
  `hardware` (`"gpu"`, …) for hardware-bound tests outside the required checks (R12).
- **`protected.toml`**: as theos-loom's today.
- **`weakening/`**: any number of `*.yml` files of ast-grep rules (its own format, parsed by
  `ast-grep-config`), each with `metadata.loom-ratchet: no-more | no-fewer`; one optional
  `weakening/loom.toml` with `format = 1`, `disable = [<built-in rule ids>]` and
  `[[threshold]]` `file`, `pointer` (RFC 6901, evaluated by `serde_json::Value::pointer` on the
  file parsed with `toml`, `serde_json` or `serde-saphyr` by its extension), `weaker = "lower" |
  "higher"`.

### 5.4 The audit (R1–R12)

`loom audit <repo>`, where `<repo>` is a component id from the planning repo (`--plan <path>`,
required) or `owner/name` (then GitHub facts need the App's installation on it).
It fetches the component's clone, checks out the default branch head (§5.1 `Checkout`), reads the
GitHub facts through `GithubReader`, runs every registered audit rule, prints the report and exits
0 when everything passes or is not applicable, 1 when a rule fails, 2 when the repo can't be read.
What each rule checks is `docs/repo-contract.md`; `loom-gate` implements exactly that document.
TU-06.1's test reads the document and asserts that every rule R1–R12 has its section, and that the
audit registry has one rule for each, and the contract registry one for each of R4–R8.

### 5.5 The contract check (R4–R8)

`ContractInput` is built in one place (`contract::input`): the PR (number, title, body, base and
head SHAs, merge base, commits with messages and trailers, changed paths with renames as delete
plus add) from git and `GithubReader`; the run behind the PR from `RunLookup` (none for Jann's
PRs); the story and its criteria from the planning repo (`loom-plan`); the approval for this head
SHA from `ApprovalLookup`. Then every registered contract rule runs on it. `loom contract <repo>
<pr>` prints the report; with `--post` it posts it as the check run `loom-contract` on the head SHA
through `CheckPoster`, conclusion `success` or `failure`, title "N of 5 rules pass", the report as
summary. The library function is `contract::evaluate(&ContractInput) -> Report` plus
`contract::post`.

### 5.6 The weakening engine (R6)

For each enabled ast-grep rule (built-in packs minus `disable`, plus the repo's own), count its
matches at the merge base and at the head (R-w) over the changed files its `language`, `files` and `ignores` select
(R-j). `no-more`: head > base fails. `no-fewer`: head < base fails unless `ApprovalLookup` has
Jann's approval for this head SHA. Each failure names the rule, its `message`, and the files and
lines of the matches added (or removed). Thresholds: read `file` at the merge base and the head, evaluate
`pointer`; a value that moved the `weaker` way fails; a pointer that resolved at base and doesn't at
head fails too. Protected paths touched without approval fail R6 as well (umbrella R6), reported
with R5's reason.

Built-in packs (`loom-gate/src/weakening/packs/*.yml`, compiled in with `include_str!`):

- **Rust:** `#[ignore]` without a reason (`no-more`); `#[allow(…)]` and `#![allow(…)]` (`no-more`);
  `#[expect(…)]` without `reason` (`no-more`); `#[test]` and `#[tokio::test]` functions
  (`no-fewer`).
- **TypeScript (and TSX):** `eslint-disable` comments (`no-more`); `.skip(` and `.only(` on
  `it`, `test`, `describe` (`no-more`); `it(…)` and `test(…)` calls (`no-fewer`).

The builder writes the patterns; each built-in rule has a positive and a negative unit test.

### 5.7 The component state

`loom-core::component`: a component's status is `Active` or `Paused { causes: BTreeSet<PauseCause> }`.
Adding a cause that is already there is a no-op; clearing the last cause makes it `Active`.
`may_start(status, origin)`: `Active` → true; paused only by `Drift` and the story's origin is
`compliance` → true; otherwise false. P05 and P08 call it before starting a run; P06 tests it.

`loom-store` (`0003_component.sql`): `component_events` (project, component, seq, kind `pause` or
`clear`, cause as `jsonb`, actor, idempotency key, time), `component_state` (written in the same
transaction, P02's D4 pattern), and `compliance_stories` (project, component, kind `files` or
`settings`, key, path, file text, blob id once pushed, rules, opened at, pushed at, closed at).
`ComponentStore::{pause, clear, status, verify}` and the story records. Every change notifies
`loom_state` like P02's moves, so the state sync wakes.

### 5.8 Drift handling (TU-06.4)

`audit_task` in `loom`: once a day at `nightly_at` (R-v) it audits every component of the project, and every
`paused_poll` it checks the default
branch head of each drift-paused component with `git ls-remote`; a new head means a merge, so it
audits that component. For each result:

1. **Fails:** `pause(Drift { rules })` (or update its rules, R-l). For each kind with failing rules
   and no open story (R-m, R-o): record a compliance story (§5.9) in `compliance_stories`.
2. **Passes:** clear the `Drift` cause; close the open stories (R-o, R-p).

The task is a library function with the clock and the `GithubReader` injected; the test runs it
with tokio's paused clock against fixture repos and a fake reader. P05's server starts it.

### 5.9 Compliance stories

A compliance story is a leaf file in the PO's story format (P01's `LeafFront` plus the body
sections P01 reads), path `components/<component>/backlog/story-compliance-<kind>-<n>.md`,
front matter `type: story`, `key` (R-n), `origin: compliance`, `loom: ready` (kind `files`) or no
`loom` key (kind `settings`). Title "Restore the repo contract: <rule names>". Body: what the audit
found (the report's reasons), and one criterion per failing rule: "`loom audit` passes <rule
name>". For kind `settings` the body says which GitHub settings Jann changes and where. The text is
rendered by `loom-gate` and must pass `loom plan check` (tested).

### 5.10 The Loom GitHub App

`loom-gate::github`, with `octocrab` (R-q). `AppClient::new(app_id, private_key)`; per repo it
finds the installation (`GET /repos/{owner}/{repo}/installation`) and uses an installation token.
It implements:

- `GithubReader`: repo settings (`GET /repos/{o}/{r}`), the rules in force on the default branch
  (`GET /repos/{o}/{r}/rules/branches/{branch}`, which covers rulesets) and classic branch
  protection (`GET /repos/{o}/{r}/branches/{branch}/protection`, 404 meaning none), check runs on a
  commit, and a PR's title, body and SHAs.
- `CheckPoster`: `POST /repos/{o}/{r}/check-runs` with `name = "loom-contract"`, `head_sha`,
  `status = completed`, `conclusion`, `output.title`, `output.summary`.

**App permissions** (in the setup guide): Checks read and write; Contents read; Pull requests
read; Metadata read; Administration read. No write permission other than Checks. No webhook.

**Setup guide** (`crates/loom-gate/README.md`, "Setting up the Loom GitHub App"), written for Jann
to follow without the code: create the App under his account (name, homepage, webhook off,
permissions as above, "Only on this account"); generate and download the private key; note the App
id; install it on the sandbox repo (and later on each component repo); where to put the key file
and which environment variables to set (R-r); how to run the live test; what a passing run looks
like on the sandbox PR; how to revoke and rotate the key.

**The live test** (`crates/loom-gate/tests/app_live.rs`, ignored, R-u): reads `LOOM_GITHUB_APP_ID`,
`LOOM_GITHUB_APP_KEY_FILE`, `LOOM_LIVE_SANDBOX_REPO` (`owner/name`) and `LOOM_LIVE_SANDBOX_PR`;
computes the contract for that PR with a fake `RunLookup`, posts `loom-contract`, reads the check
runs of the head SHA back and asserts one named `loom-contract` whose `app.id` is the App's id; then
reads the sandbox's default-branch rules and repo settings through the App. Jann runs it with
`cargo nextest run -p loom-gate --run-ignored only app_live`.

### 5.11 Writing to the planning repo

P02's `StateSync` flush renders `_state/` from the database. P06 widens what a flush writes:

1. `_state/<component>/component.toml` for every component with events (`format = 1`,
   `status = "active" | "paused"`, `causes = [...]`), so `_state/` stays wholly Loom's (P02 R-h).
2. Every compliance story recorded and not yet pushed: written at its path **only if no file exists
   there** on the fetched `main` (else a new number is taken and recorded).
3. Every open story to drop (R-p): `status: dropped` set, only if its blob id at the fetched
   `main` equals the recorded one.

The staged-paths check of P02 (`OutsideState`) becomes: everything staged is under `_state/`, or is
an added file that is a recorded compliance story path, or is a modification of a recorded
story to drop whose base blob matched. Anything else is an error and nothing is committed. After a
successful push, the story's blob id and push time are recorded. The commit message names the
compliance stories it adds. Retry, never merge, rebase or force, as P02.

### 5.12 The companion PR (protected, before the implementation)

On `gate/p06-loom-files`, touching only protected paths, waiting for Jann:

- theos-loom's `.loom/checks.toml`: `roles = ["secrets"]` on the `gate` check (it runs
  `secrets`); nothing else changes.
- `.loom/weakening/loom.toml`: `format = 1` and a `[[threshold]]` per floor in
  `gate/thresholds.toml` (weaker = `lower`).
- `.github/actions/setup/action.yml` (or the workflow): gitleaks installed, at the version
  `gate/tools.toml` pins, also for the `test` and `coverage` jobs, so R10's tests run the real tool
  (R-s).
- Any `xtask` test that pins the content of `.loom/checks.toml` or the setup action, updated.

### 5.13 Tests and CI

- **Fixture repos** (`crates/loom-gate/tests/fixtures/repos/`): each fixture is a directory tree
  plus a `github.toml` of fake GitHub facts. A test helper turns a tree into a git repo in a temp
  directory (commits through `loom_run::git`), so fixtures are plain files in this repo and not
  nested git repos. One passing fixture with every rule satisfied (Rust and TypeScript), and per
  rule a failing variant expressed as a small overlay on it (files added, changed or removed,
  facts changed), so a fixture never drifts from the passing one.
- **PR fixtures** for the contract: a base overlay and a head overlay on the passing repo, plus
  the fake run, story and approval. One passing PR, and per rule R4–R8 at least one failing PR
  per case the contract document lists.
- Store tests use the throwaway database (T4b). The drift test uses a local bare repo as the
  planning remote, as P02's sync tests do.
- No test reaches GitHub except the ignored live test.

## 6. How each AC is proven

| AC | Proof |
|---|---|
| TU-06.1 | A test reads `docs/repo-contract.md` and asserts sections R1–R12 each exist with a "Check" part, and that the audit registry has exactly one rule per R1–R12 and the contract registry one per R4–R8, with the same names. |
| TU-06.2 | Per rule R1–R12: the audit of the passing fixture gives `Pass` (or `NotApplicable` with its reason) for it, and the audit of its failing fixture gives `Fail` with the expected reason. `loom audit` CLI tests: exit codes 0, 1, 2 and the table. |
| TU-06.3 | Per rule R4–R8, per violation case of the contract document: `contract::evaluate` on the PR fixture fails that rule with the expected reason, and the passing PR passes all five; `contract::post` sends `loom-contract` with conclusion `failure` or `success` through the fake `CheckPoster`; the live test posts it through the real App. |
| TU-06.4 | `audit_task` with a paused clock: at the nightly time, a fixture whose branch protection drifted and one whose declared check is gone each get a `Drift` pause and a compliance story in the planning remote's `backlog/` (settings: draft; files: `ready`), and `loom plan check` passes on it; `may_start` refuses other stories and allows the compliance story; after the fixture is repaired and a new head appears, the re-audit clears the pause and the settings story is dropped; a second failing night pushes no second story; a `files` story whose PR merged while the audit still fails is closed and the next failing audit pushes a new one; an untouched `queued` `files` story is dropped when the audit passes without it, one with a run under way is left. |

Every test carries `// AC: TU-06.n`.

## 7. Interfaces other phases use

- `loom_gate::contract::{evaluate, post, ContractInput}`: P07 calls them for every PR it polls.
- `loom_gate::ports::{RunLookup, ApprovalLookup}`: P05 implements `RunLookup` from its run records
  (and writes the `Loom-Story`/`Loom-Run` trailers, R-k); P07 implements `ApprovalLookup` with
  `loom-approval`.
- `loom_gate::github::AppClient`: P07 posts `loom-review` and `loom-approval` with it.
- `loom_core::component::may_start` and `loom_store::ComponentStore`: P05 and P08 before starting a
  run; P07 pauses for R11 (`RedMain`); P16 for Jann (`Jann`).
- `loom::audit_task`: P05's server starts it; P18's onboarding calls the audit.

## 8. Risks

1. **ast-grep's crates and the build.** `ast-grep-language` (0.51) compiles tree-sitter grammars
   (C code). Its features are per grammar: depend on it with `default-features = false` and only
   `tree-sitter-rust` and `tree-sitter-typescript`. A grammar whose licence `cargo deny` refuses is
   a stop-and-ask, never a `deny.toml` change in the implementation PR. A rule file naming a
   language Loom wasn't built with is an R6 audit failure that names the language, not a crash.
2. **`octocrab` and the TLS stack.** Its defaults pull `aws-lc-rs` for JWT signing. Use
   `default-features = false` with `rustls`, `rustls-ring`, `jwt-rust-crypto`, `default-client`,
   `retry`, `timeout` and `tracing`, so TLS stays on `ring` as sqlx's. If it still pulls a second
   TLS stack or a refused licence, stop and ask.
3. **The rules endpoint and classic protection.** A repo may use either, or both. The audit merges
   both into one view; a fixture of each kind is tested.
4. **A component with no Loom run yet.** Until P05, every PR looks like Jann's (R-e). The contract
   is fully tested with the fake `RunLookup`.
5. **The flush now writes outside `_state/`.** The staged-paths check of §5.11 is the guard; its
   tests include a story path that already exists on `main` (a new number is taken) and a settings
   story Jann edited (left alone).

## 9. Left to the builder

The ast-grep patterns of the built-in packs (§5.6, each with its tests); message and reason
wording; the table layout; the internal split of `audit_task`; index choices; fixture contents
beyond §5.13; the commit message body of a flush with stories; config key names other than those
named here.
