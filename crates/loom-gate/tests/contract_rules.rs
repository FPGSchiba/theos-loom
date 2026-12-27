//! TU-06.3: the `loom-contract` check of a pull request, rule by rule (`docs/repo-contract.md`).
//!
//! Every case builds a pull request on the passing fixture (`support::Fixture::pr`), clones it as
//! Loom's own clone would be, and runs `build_input` and `evaluate` with fake GitHub, run records
//! and approvals.

#[expect(
    dead_code,
    reason = "this binary needs the pull request builder, not the repository one"
)]
mod support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use loom_core::run::RunId;
use loom_gate::audit::PlanContext;
use loom_gate::contract::{ContractInput, build_input, evaluate, post, to_check_run};
use loom_gate::ports::PullRequestFacts;
use loom_gate::repo::{Checkout, RepoId};
use loom_gate::report::{Report, RuleId, RuleResult, Verdict};
use loom_gate::testing::{FakeApprovals, FakeGithub, FakeRuns};
use loom_run::git;
use support::{Fixture, PrFixture};

type Res<T> = Result<T, Box<dyn std::error::Error>>;
type TestResult = Res<()>;

const STORY: &str = "ED-1";
/// The run that opened the PR.
const RUN: &str = "6f1c3e0a-5b7d-4c2e-9a10-000000000001";
/// A second run of the same story on the same PR (the refiner's, or a retry).
const RUN_2: &str = "6f1c3e0a-5b7d-4c2e-9a10-000000000002";
/// A run id the run record doesn't list.
const OTHER_RUN: &str = "6f1c3e0a-5b7d-4c2e-9a10-0000000000ff";
const CONTRACT: [RuleId; 5] = [RuleId::R4, RuleId::R5, RuleId::R6, RuleId::R7, RuleId::R8];

/// What a Loom PR on the passing fixture gives: every rule passes.
const LOOM_BASELINE: [Verdict; 5] = [Verdict::Pass; 5];
/// What a PR of Jann's gives: no story (R4) and no forbidden paths (R7).
const JANN_BASELINE: [Verdict; 5] = [
    Verdict::NotApplicable,
    Verdict::Pass,
    Verdict::Pass,
    Verdict::NotApplicable,
    Verdict::Pass,
];

fn planning_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/planning")
}

/// The trailers Loom's runs write (ruling R-k).
fn trailers(story: &str, run: &str) -> String {
    format!("Loom-Story: {story}\nLoom-Run: {run}")
}

/// A commit message of the run `RUN` for `story`.
fn loom_message(subject: &str, story: &str) -> String {
    format!("{subject}\n\n{}", trailers(story, RUN))
}

/// A pull request under judgement: the repository, what GitHub says of it, its run and the
/// approvals.
struct Case {
    fixture: PrFixture,
    pr: PullRequestFacts,
    runs: FakeRuns,
    approvals: FakeApprovals,
}

impl Case {
    /// A PR of Jann's: no run behind it.
    async fn janns(base: &[&str], head: &[&str], messages: &[&str]) -> Res<Self> {
        let fixture = Fixture::pr(base, head, messages).await?;
        let pr = fixture.pr.clone();
        Ok(Self {
            fixture,
            pr,
            runs: FakeRuns::none(),
            approvals: FakeApprovals::none(),
        })
    }

    /// A PR of the run `RUN` for `STORY`: every commit and the body carry its trailers.
    async fn loom(base: &[&str], head: &[&str], subjects: &[&str]) -> Res<Self> {
        Self::loom_for(STORY, base, head, subjects).await
    }

    /// A PR of the run `RUN` for `story`: every commit and the body carry its trailers.
    async fn loom_for(story: &str, base: &[&str], head: &[&str], subjects: &[&str]) -> Res<Self> {
        let messages: Vec<String> = subjects.iter().map(|s| loom_message(s, story)).collect();
        let messages: Vec<&str> = messages.iter().map(String::as_str).collect();
        let fixture = Fixture::pr(base, head, &messages).await?;
        let mut pr = fixture.pr.clone();
        subjects
            .first()
            .copied()
            .unwrap_or("feat: head")
            .clone_into(&mut pr.title);
        pr.body = format!("What the run did.\n\n{}\n", trailers(story, RUN));
        Ok(Self {
            fixture,
            pr,
            runs: FakeRuns::none().with_run(1, story, &[RUN.parse()?, RUN_2.parse::<RunId>()?]),
            approvals: FakeApprovals::none(),
        })
    }

    /// Adds files to the head with one more commit, through git's index so that a path that
    /// differs from a tracked one only in case stays its own path on any file system.
    async fn commit_paths(&mut self, files: &[(&str, &str)], message: &str) -> TestResult {
        let repo = &self.fixture.path;
        git::run_str(Some(repo), &["config", "core.ignorecase", "false"]).await?;
        let scratch = tempfile::tempdir()?;
        for (index, (path, content)) in files.iter().enumerate() {
            let blob_file = scratch.path().join(index.to_string());
            std::fs::write(&blob_file, content)?;
            let blob_path = blob_file.to_string_lossy().into_owned();
            let blob = git::run_str(Some(repo), &["hash-object", "-w", "--", &blob_path]).await?;
            let info = format!("100644,{blob},{path}");
            git::run_str(Some(repo), &["update-index", "--add", "--cacheinfo", &info]).await?;
        }
        git::run_str(
            Some(repo),
            &[
                "-c",
                "user.name=Loom Fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "commit",
                "-q",
                "-m",
                message,
            ],
        )
        .await?;
        let head = git::run_str(Some(repo), &["rev-parse", "HEAD"]).await?;
        self.fixture.head.clone_from(&head);
        self.pr.head_sha = head;
        Ok(())
    }

    /// Moves `main` on by one empty commit and merges it into the head the way GitHub's "Update
    /// branch" does: a merge commit with git's own message, which is no Conventional Commit and
    /// carries no trailers. The PR's base becomes the new `main`.
    async fn merge_main_into_head(&mut self) -> TestResult {
        let repo = &self.fixture.path;
        let identity = [
            "-c",
            "user.name=Loom Fixture",
            "-c",
            "user.email=fixture@example.invalid",
        ];
        let tree = format!("{}^{{tree}}", self.pr.base_sha);
        let mut args = identity.to_vec();
        args.extend([
            "commit-tree",
            &tree,
            "-p",
            &self.pr.base_sha,
            "-m",
            "chore: on main",
        ]);
        let main = git::run_str(Some(repo), &args).await?;
        git::run_str(Some(repo), &["update-ref", "refs/heads/main", &main]).await?;
        let head_tree = format!("{}^{{tree}}", self.pr.head_sha);
        let message = "Merge branch 'main' into head";
        let mut args = identity.to_vec();
        args.extend([
            "commit-tree",
            &head_tree,
            "-p",
            &self.pr.head_sha,
            "-p",
            &main,
            "-m",
            message,
        ]);
        let merge = git::run_str(Some(repo), &args).await?;
        git::run_str(Some(repo), &["update-ref", "refs/heads/head", &merge]).await?;
        self.fixture.head.clone_from(&merge);
        self.fixture.base.clone_from(&main);
        self.pr.head_sha = merge;
        self.pr.base_sha = main;
        Ok(())
    }

    /// Runs the contract with the fixture planning repo.
    async fn report(&self) -> Res<Report> {
        Ok(evaluate(&self.input(Some(&planning_dir())).await?))
    }

    /// Builds the contract's input: publishes the head as `refs/pull/1/head`, clones the
    /// repository the way Loom does and asks the fakes and, when given, the planning repo at
    /// `planning`.
    async fn input(&self, planning: Option<&Path>) -> Res<ContractInput> {
        let repo_path = &self.fixture.path;
        git::run_str(
            Some(repo_path),
            &["update-ref", "refs/pull/1/head", &self.pr.head_sha],
        )
        .await?;
        let data = tempfile::tempdir()?;
        let url = repo_path.to_string_lossy().into_owned();
        let checkout = Checkout::open_or_clone(
            data.path(),
            "pass",
            &url,
            &loom_run::git_auth::GitAuth::ambient(),
        )
        .await?;
        let planning = planning.map(loom_plan::read).transpose()?;
        let plan = planning.as_ref().map(|repo| PlanContext {
            repo,
            component: "pass".to_owned(),
            merged_stories: BTreeSet::new(),
        });
        let github = FakeGithub::default().with_pr(self.pr.clone());
        let id: RepoId = "acme/pass".parse()?;
        let input = build_input(
            &checkout,
            &github,
            &self.runs,
            &self.approvals,
            plan,
            &id,
            1,
        )
        .await?;
        Ok(input)
    }
}

fn copy_dir(from: &Path, to: &Path) -> TestResult {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn result(report: &Report, rule: RuleId) -> Res<&RuleResult> {
    report
        .results
        .iter()
        .find(|r| r.rule == rule)
        .ok_or_else(|| format!("{rule} did not run").into())
}

/// Asserts every rule has the verdict of `baseline`.
fn assert_verdicts(report: &Report, baseline: [Verdict; 5]) -> TestResult {
    let rules: Vec<RuleId> = report.results.iter().map(|r| r.rule).collect();
    assert_eq!(rules, CONTRACT, "the contract runs R4..R8: {report:?}");
    for (rule, want) in CONTRACT.into_iter().zip(baseline) {
        let got = result(report, rule)?;
        assert_eq!(got.verdict, want, "{rule}: {:?}", got.reasons);
    }
    Ok(())
}

/// Asserts `rule` failed with a reason that holds every one of `needles`, and that every other
/// rule kept its verdict of `baseline`.
fn assert_only_fails(
    report: &Report,
    rule: RuleId,
    baseline: [Verdict; 5],
    needles: &[&str],
) -> TestResult {
    let mut expected = baseline;
    for (slot, id) in expected.iter_mut().zip(CONTRACT) {
        if id == rule {
            *slot = Verdict::Fail;
        }
    }
    assert_verdicts(report, expected)?;
    assert_reason(report, rule, needles)
}

/// Asserts one reason of `rule` holds every one of `needles`.
fn assert_reason(report: &Report, rule: RuleId, needles: &[&str]) -> TestResult {
    let got = result(report, rule)?;
    assert!(
        got.reasons
            .iter()
            .any(|reason| needles.iter().all(|n| reason.contains(n))),
        "{rule}: no reason has {needles:?}: {:?}",
        got.reasons
    );
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn pass_pr_passes_all_five() -> TestResult {
    let case = Case::loom(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    assert_verdicts(&case.report().await?, LOOM_BASELINE)
}

// AC: TU-06.3
#[tokio::test]
async fn janns_pr_passes_with_r4_and_r7_not_applicable() -> TestResult {
    let case = Case::janns(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    assert_verdicts(&case.report().await?, JANN_BASELINE)
}

// ---- R4 ----

// AC: TU-06.3
#[tokio::test]
async fn r04_contract_fails_when_criterion_untagged() -> TestResult {
    let case = Case::loom(&[], &["prs/untag-lib"], &["test: drop a tag"]).await?;
    let report = case.report().await?;
    assert_only_fails(&report, RuleId::R4, LOOM_BASELINE, &["ED-1.1", "Rust adds"])
}

// AC: TU-06.3
#[tokio::test]
async fn r04_contract_fails_when_unknown_id_in_changed_file() -> TestResult {
    let case = Case::loom(&[], &["prs/unknown-tag"], &["test: add a test"]).await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R4,
        LOOM_BASELINE,
        &["src/extra.rs", "line 3", "ED-9.9"],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r04_contract_fails_when_story_unknown() -> TestResult {
    // The trailers name the run record's story, so R8 holds and only R4 judges the story.
    let case = Case::loom_for("ED-77", &[], &["prs/docs-note"], &["docs: add a note"]).await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R4,
        LOOM_BASELINE,
        &["ED-77", "planning repo"],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r04_contract_fails_naming_a_component_the_planning_repo_lacks() -> TestResult {
    let scratch = tempfile::tempdir()?;
    let planning = scratch.path().join("planning");
    copy_dir(&planning_dir(), &planning)?;
    std::fs::remove_dir_all(planning.join("components/pass"))?;
    let case = Case::loom(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    let report = evaluate(&case.input(Some(&planning)).await?);
    let mut expected = LOOM_BASELINE;
    expected[0] = Verdict::Fail;
    expected[3] = Verdict::Fail;
    assert_verdicts(&report, expected)?;
    assert_reason(&report, RuleId::R4, &["component `pass`", "planning repo"])?;
    let r4 = &result(&report, RuleId::R4)?.reasons;
    assert!(
        r4.iter().all(|r| !r.contains("names the story")),
        "the story is not what is missing: {r4:?}"
    );
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn r04_no_story_for_janns_pr() -> TestResult {
    let case = Case::janns(&[], &["prs/untag-lib"], &["test: drop a tag"]).await?;
    let report = case.report().await?;
    assert_verdicts(&report, JANN_BASELINE)?;
    assert_reason(&report, RuleId::R4, &["no story"])
}

// AC: TU-06.3
#[tokio::test]
async fn r04_contract_fails_for_janns_pr_with_unknown_id_in_changed_file() -> TestResult {
    let case = Case::janns(&[], &["prs/unknown-tag"], &["test: add a test"]).await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R4,
        JANN_BASELINE,
        &["src/extra.rs", "ED-9.9"],
    )
}

// ---- R5 ----

// AC: TU-06.3
#[tokio::test]
async fn r05_contract_fails_when_protected_without_approval() -> TestResult {
    let case = Case::janns(&[], &["prs/claude-md-edit"], &["docs: more commands"]).await?;
    let report = case.report().await?;
    let mut expected = JANN_BASELINE;
    expected[1] = Verdict::Fail;
    expected[2] = Verdict::Fail;
    assert_verdicts(&report, expected)?;
    assert_reason(&report, RuleId::R5, &["CLAUDE.md", "approval"])
}

// AC: TU-06.3
#[tokio::test]
async fn r05_contract_passes_with_approval_for_this_head() -> TestResult {
    let mut case = Case::janns(&[], &["prs/claude-md-edit"], &["docs: more commands"]).await?;
    case.approvals = FakeApprovals::none().with_approval(1, &case.pr.head_sha);
    assert_verdicts(&case.report().await?, JANN_BASELINE)
}

// AC: TU-06.3
#[tokio::test]
async fn r05_contract_fails_with_approval_for_old_head() -> TestResult {
    let mut case = Case::janns(
        &[],
        &["prs/claude-md-edit"],
        &["docs: more commands", "docs: and one more commit"],
    )
    .await?;
    let old_head = git::run_str(Some(&case.fixture.path), &["rev-parse", "HEAD~1"]).await?;
    assert_ne!(old_head, case.pr.head_sha);
    case.approvals = FakeApprovals::none().with_approval(1, &old_head);
    let report = case.report().await?;
    assert_eq!(result(&report, RuleId::R5)?.verdict, Verdict::Fail);
    assert_reason(&report, RuleId::R5, &["CLAUDE.md", &case.pr.head_sha[..7]])
}

// AC: TU-06.3
#[tokio::test]
async fn r05_contract_fails_when_workspace_lints_table_touched() -> TestResult {
    let case = Case::janns(
        &["prs/protect-lints-table"],
        &["workspace-lints"],
        &["build: lints"],
    )
    .await?;
    let report = case.report().await?;
    let mut expected = JANN_BASELINE;
    expected[1] = Verdict::Fail;
    expected[2] = Verdict::Fail;
    assert_verdicts(&report, expected)?;
    assert_reason(&report, RuleId::R5, &["Cargo.toml#workspace.lints"])
}

// AC: TU-06.3
#[tokio::test]
async fn r05_contract_fails_when_base_has_no_protected_toml() -> TestResult {
    // The head restores nothing: the base is what the PR is judged by.
    let case = Case::janns(&["no-loom"], &["prs/docs-note"], &["docs: add a note"]).await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R5,
        JANN_BASELINE,
        &[".loom/protected.toml", "missing"],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn protected_path_other_case_still_protected() -> TestResult {
    for path in [".GITHUB/workflows/ci.yml", "claude.md"] {
        let mut case = Case::janns(&[], &[], &["ci: start"]).await?;
        case.commit_paths(&[(path, "changed\n")], "ci: another case")
            .await?;
        let report = case.report().await?;
        let mut expected = JANN_BASELINE;
        expected[1] = Verdict::Fail;
        expected[2] = Verdict::Fail;
        assert_verdicts(&report, expected)?;
        assert_reason(&report, RuleId::R5, &[path])?;
        assert_reason(&report, RuleId::R6, &[path])?;

        case.approvals = FakeApprovals::none().with_approval(1, &case.pr.head_sha);
        assert_verdicts(&case.report().await?, JANN_BASELINE)?;
    }
    Ok(())
}

// ---- R6 ----

// AC: TU-06.3
#[tokio::test]
async fn r06_contract_fails_when_ignore_added() -> TestResult {
    let case = Case::janns(&[], &["prs/ignore-test"], &["test: park a test"]).await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R6,
        JANN_BASELINE,
        &[
            "rust-ignore-without-reason",
            "skips a test",
            "src/lib.rs line 19",
        ],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r06_contract_fails_when_test_deleted_without_approval() -> TestResult {
    let case = Case::janns(&[], &["prs/drop-test"], &["test: drop the test"]).await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R6,
        JANN_BASELINE,
        &["rust-test", "src/lib.rs line 13", "approval"],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r06_contract_passes_test_deleted_with_approval() -> TestResult {
    let mut case = Case::janns(&[], &["prs/drop-test"], &["test: drop the test"]).await?;
    case.approvals = FakeApprovals::none().with_approval(1, &case.pr.head_sha);
    assert_verdicts(&case.report().await?, JANN_BASELINE)
}

// AC: TU-06.3
#[tokio::test]
async fn r06_contract_fails_when_floor_lowered() -> TestResult {
    let case = Case::janns(&["prs/floor"], &["prs/floor-lowered"], &["ci: lower"]).await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R6,
        JANN_BASELINE,
        &["gate/thresholds.toml", "/floor/pass", "80", "70"],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r06_contract_fails_when_threshold_pointer_no_longer_resolves() -> TestResult {
    let case = Case::janns(&["prs/floor"], &["prs/floor-gone"], &["ci: rename"]).await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R6,
        JANN_BASELINE,
        &["gate/thresholds.toml", "/floor/pass", "no longer resolves"],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r06_contract_fails_when_protected_without_approval() -> TestResult {
    let case = Case::janns(&[], &["prs/claude-md-edit"], &["docs: more commands"]).await?;
    let report = case.report().await?;
    assert_eq!(result(&report, RuleId::R6)?.verdict, Verdict::Fail);
    let r5 = &result(&report, RuleId::R5)?.reasons;
    let r6 = &result(&report, RuleId::R6)?.reasons;
    assert!(
        r5.iter().all(|reason| r6.contains(reason)),
        "R6 gives R5's reasons: {r5:?} / {r6:?}"
    );
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn broken_weakening_rule_fails_r6_only() -> TestResult {
    let case = Case::loom(
        &["prs/broken-weakening"],
        &["prs/docs-note"],
        &["docs: a note"],
    )
    .await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R6,
        LOOM_BASELINE,
        &[".loom/weakening/bad.yml"],
    )?;

    let case = Case::loom(&["bad-loom-toml"], &["prs/docs-note"], &["docs: a note"]).await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R6,
        LOOM_BASELINE,
        &[".loom/weakening/loom.toml"],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn moved_test_file_passes_r6_and_r4() -> TestResult {
    let case = Case::loom(&[], &["prs/moved-lib"], &["refactor: move the library"]).await?;
    let input = case.input(Some(&planning_dir())).await?;
    // The deleted file's test counts at the merge base, the added file's at the head (R-j).
    let outcomes = input.ratchets.as_ref().map_err(|r| format!("{r:?}"))?;
    let tests = outcomes
        .iter()
        .find(|o| o.rule_id == "rust-test")
        .ok_or("no rust-test outcome")?;
    assert_eq!((tests.base, tests.head), (1, 1), "{tests:?}");
    assert_verdicts(&evaluate(&input), LOOM_BASELINE)
}

// AC: TU-06.3
#[tokio::test]
async fn r06_contract_fails_when_test_file_deleted_without_approval() -> TestResult {
    let case = Case::janns(&[], &["prs/delete-lib"], &["refactor: drop the library"]).await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R6,
        JANN_BASELINE,
        &["rust-test", "src/lib.rs line 13", "approval"],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn without_a_planning_repo_r4_and_r7_do_not_apply() -> TestResult {
    let case = Case::loom(&[], &["prs/touch-lock"], &["build: touch the lock"]).await?;
    let report = evaluate(&case.input(None).await?);
    assert_verdicts(&report, JANN_BASELINE)?;
    assert_reason(&report, RuleId::R4, &["no planning repo"])?;
    assert_reason(&report, RuleId::R7, &["no planning repo"])
}

// ---- R7 ----

// AC: TU-06.3
#[tokio::test]
async fn r07_contract_fails_when_loom_pr_touches_forbidden() -> TestResult {
    let case = Case::loom(&[], &["prs/touch-lock"], &["build: touch the lock"]).await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R7,
        LOOM_BASELINE,
        &["`Cargo.lock` matches the forbidden path `Cargo.lock`"],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r07_contract_fails_when_loom_pr_touches_a_path_a_wildcard_forbids() -> TestResult {
    let case = Case::loom(&[], &["prs/touch-pnpm-lock"], &["build: touch the lock"]).await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R7,
        LOOM_BASELINE,
        &["`web/pnpm-lock.yaml`", "`**/pnpm-lock.yaml`"],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r07_not_applicable_for_janns_pr() -> TestResult {
    let case = Case::janns(&[], &["prs/touch-lock"], &["build: touch the lock"]).await?;
    let report = case.report().await?;
    assert_verdicts(&report, JANN_BASELINE)?;
    assert_reason(&report, RuleId::R7, &["Jann"])
}

// ---- R8 ----

// AC: TU-06.3
#[tokio::test]
async fn r08_contract_fails_when_title_not_conventional() -> TestResult {
    let mut case = Case::loom(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    case.pr.title = "Add a note".to_owned();
    let report = case.report().await?;
    assert_only_fails(&report, RuleId::R8, LOOM_BASELINE, &["title", "Add a note"])
}

// AC: TU-06.3
#[tokio::test]
async fn r08_contract_fails_when_commit_not_conventional() -> TestResult {
    let case = Case::janns(
        &[],
        &["prs/docs-note"],
        &["docs: add a note", "Fix the thing"],
    )
    .await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R8,
        JANN_BASELINE,
        &["Fix the thing", &case.pr.head_sha[..7]],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r08_contract_skips_a_merge_commit_of_the_base() -> TestResult {
    // Decision 0041: a merge commit is neither judged for its form nor for the trailers.
    let mut case = Case::loom(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    case.merge_main_into_head().await?;
    assert_verdicts(&case.report().await?, LOOM_BASELINE)
}

// AC: TU-06.3
#[tokio::test]
async fn r08_contract_still_fails_a_plain_commit_after_a_merge() -> TestResult {
    let mut case = Case::janns(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    case.merge_main_into_head().await?;
    case.commit_paths(
        &[(
            "docs/more.md",
            "More.
",
        )],
        "Fix the thing",
    )
    .await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R8,
        JANN_BASELINE,
        &["Fix the thing", &case.pr.head_sha[..7]],
    )?;
    let reasons = &result(&report, RuleId::R8)?.reasons;
    assert!(
        reasons.iter().all(|r| !r.contains("Merge branch")),
        "the merge commit was judged: {reasons:?}"
    );
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn r08_contract_passes_commits_of_two_runs_of_the_story() -> TestResult {
    // Decision 0042: a story PR holds the commits of every run of its story.
    let mut case = Case::loom(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    let message = format!(
        "docs: one more

{}",
        trailers(STORY, RUN_2)
    );
    case.commit_paths(
        &[(
            "docs/more.md",
            "More.
",
        )],
        &message,
    )
    .await?;
    case.pr.body = format!(
        "What the runs did.

{}
Loom-Run: {RUN_2}
",
        trailers(STORY, RUN)
    );
    assert_verdicts(&case.report().await?, LOOM_BASELINE)
}

// AC: TU-06.3
#[tokio::test]
async fn r08_contract_fails_when_trailer_names_other_run() -> TestResult {
    let mut case = Case::loom(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    let message = format!(
        "docs: one more

{}",
        trailers(STORY, OTHER_RUN)
    );
    case.commit_paths(
        &[(
            "docs/more.md",
            "More.
",
        )],
        &message,
    )
    .await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R8,
        LOOM_BASELINE,
        &[
            &case.pr.head_sha[..7],
            "Loom-Run",
            OTHER_RUN,
            "not one of the runs",
        ],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r08_contract_fails_when_loom_run_is_no_run_id() -> TestResult {
    let mut case = Case::loom(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    let message = format!(
        "docs: one more

{}",
        trailers(STORY, "run-2")
    );
    case.commit_paths(
        &[(
            "docs/more.md",
            "More.
",
        )],
        &message,
    )
    .await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R8,
        LOOM_BASELINE,
        &[&case.pr.head_sha[..7], "Loom-Run: run-2", "isn't a run id"],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r08_contract_fails_when_a_commit_names_another_story() -> TestResult {
    let mut case = Case::loom(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    let message = format!(
        "docs: one more

{}",
        trailers("ED-2", RUN)
    );
    case.commit_paths(
        &[(
            "docs/more.md",
            "More.
",
        )],
        &message,
    )
    .await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R8,
        LOOM_BASELINE,
        &[&case.pr.head_sha[..7], "Loom-Story", "ED-2", STORY],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r08_contract_fails_when_commit_lacks_trailer() -> TestResult {
    let mut case = Case::loom(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    case.commit_paths(&[("docs/more.md", "More.\n")], "docs: one more")
        .await?;
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R8,
        LOOM_BASELINE,
        &[&case.pr.head_sha[..7], "Loom-Story"],
    )
}

// AC: TU-06.3
#[tokio::test]
async fn r08_contract_fails_when_body_lacks_trailer() -> TestResult {
    let mut case = Case::loom(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    case.pr.body = "What the run did.\n".to_owned();
    let report = case.report().await?;
    assert_only_fails(&report, RuleId::R8, LOOM_BASELINE, &["body", "Loom-Run"])
}

// AC: TU-06.3
#[tokio::test]
async fn r08_contract_fails_when_body_names_other_story() -> TestResult {
    let mut case = Case::loom(&[], &["prs/docs-note"], &["docs: add a note"]).await?;
    case.pr.body = format!("{}\n", trailers("ED-2", RUN));
    let report = case.report().await?;
    assert_only_fails(
        &report,
        RuleId::R8,
        LOOM_BASELINE,
        &["body", "Loom-Story", "ED-2", STORY],
    )
}

// ---- posting ----

// AC: TU-06.3
#[tokio::test]
async fn post_sends_loom_contract_failure_and_success() -> TestResult {
    let github = FakeGithub::default();
    let repo: RepoId = "acme/pass".parse()?;
    let failing = Report::new(vec![
        RuleResult::pass(RuleId::R4),
        RuleResult::fail(RuleId::R5, vec!["`CLAUDE.md` changed".to_owned()]),
        RuleResult::pass(RuleId::R6),
        RuleResult::not_applicable(RuleId::R7, "a PR of Jann's"),
        RuleResult::pass(RuleId::R8),
    ]);
    let passing = Report::new(
        CONTRACT
            .into_iter()
            .map(RuleResult::pass)
            .collect::<Vec<_>>(),
    );
    post(&github, &repo, &failing, "abc123").await?;
    post(&github, &repo, &passing, "def456").await?;
    let posted = github.posted();
    assert_eq!(posted.len(), 2);
    let (to, failure) = &posted[0];
    assert_eq!(to, &repo);
    assert_eq!(failure.name, "loom-contract");
    assert_eq!(failure.head_sha, "abc123");
    assert!(!failure.success);
    assert_eq!(failure.title, "4 of 5 rules pass");
    assert!(
        failure.summary.contains("R5") && failure.summary.contains("`CLAUDE.md` changed"),
        "{}",
        failure.summary
    );
    let (_, success) = &posted[1];
    assert_eq!(success.name, "loom-contract");
    assert_eq!(success.head_sha, "def456");
    assert!(success.success);
    assert_eq!(success.title, "5 of 5 rules pass");
    assert_eq!(to_check_run(&passing, "def456"), *success);
    Ok(())
}

// AC: TU-06.3
#[test]
fn a_huge_report_is_posted_with_a_summary_github_takes() {
    let reasons: Vec<String> = (0..20_000)
        .map(|n| format!("`tests/t{n}.rs` loses a test: `#[test] fn case_{n}()`"))
        .collect();
    let report = Report::new(vec![RuleResult::fail(RuleId::R6, reasons)]);
    let check = to_check_run(&report, "abc123");
    assert!(
        check.summary.chars().count() < 65_535,
        "{}",
        check.summary.chars().count()
    );
    assert!(
        check.summary.contains("t0.rs"),
        "the first reasons are shown"
    );
    assert!(
        check.summary.trim_end().ends_with("more lines not shown"),
        "the cut is said"
    );
}
