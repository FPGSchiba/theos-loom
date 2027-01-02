//! The audit's rules R1, R2, R9, R10, R11 and R12 over fixture repositories.

#[expect(
    dead_code,
    reason = "this binary needs the repository builder, not the pull request one"
)]
mod support;

use std::path::PathBuf;

use loom_gate::audit::{AuditInput, SecretScan, build_audit_input, run_audit};
use loom_gate::ports::GithubError;
use loom_gate::repo::{Checkout, RepoId};
use loom_gate::report::{Report, RuleId, RuleResult, Verdict};
use loom_gate::testing::FakeGithub;
use support::Fixture;

type Res<T> = Result<T, Box<dyn std::error::Error>>;
type TestResult = Res<()>;

const APP_ID: u64 = 424_242;

/// The six rules this file covers.
const COVERED: [RuleId; 6] = [
    RuleId::R1,
    RuleId::R2,
    RuleId::R9,
    RuleId::R10,
    RuleId::R11,
    RuleId::R12,
];

fn repo_id() -> Res<RepoId> {
    Ok("acme/pass".parse()?)
}

async fn audit_with(fixture: &Fixture, scan: SecretScan) -> Res<Report> {
    let checkout = Checkout::at(&fixture.path);
    let github = FakeGithub::with_facts(fixture.facts.clone());
    let input =
        build_audit_input(&checkout, &repo_id()?, "main", &github, APP_ID, None, scan).await?;
    assert_eq!(input.commit, fixture.head);
    Ok(run_audit(&input).await)
}

async fn audit(fixture: &Fixture) -> Res<Report> {
    audit_with(fixture, SecretScan::from_path()).await
}

async fn built(overlays: &[&str]) -> Res<Fixture> {
    Ok(Fixture::build("pass", overlays).await?)
}

fn result(report: &Report, rule: RuleId) -> Res<&RuleResult> {
    report
        .results
        .iter()
        .find(|r| r.rule == rule)
        .ok_or_else(|| format!("{rule} did not run").into())
}

/// Asserts `rule` failed and one reason `loom audit` shows (judged or error) holds every one of
/// `needles`.
fn assert_fails(report: &Report, rule: RuleId, needles: &[&str]) -> TestResult {
    let got = result(report, rule)?;
    let shown: Vec<String> = got.shown_reasons().collect();
    assert_eq!(got.verdict, Verdict::Fail, "{rule}: {shown:?}");
    assert!(
        shown
            .iter()
            .any(|reason| needles.iter().all(|n| reason.contains(n))),
        "{rule}: no reason has {needles:?}: {shown:?}"
    );
    Ok(())
}

async fn fails(overlays: &[&str], rule: RuleId, needles: &[&str]) -> TestResult {
    let report = audit(&built(overlays).await?).await?;
    assert_fails(&report, rule, needles)
}

// AC: TU-06.2
#[tokio::test]
async fn audit_of_pass_fixture_passes_r1_r2_r9_r10_r11_r12() -> TestResult {
    let report = audit(&built(&[]).await?).await?;
    for rule in COVERED {
        let got = result(&report, rule)?;
        let want = if rule == RuleId::R12 {
            Verdict::NotApplicable
        } else {
            Verdict::Pass
        };
        assert_eq!(got.verdict, want, "{rule}: {:?}", got.reasons);
    }
    assert!(
        result(&report, RuleId::R12)?.reasons[0].contains("no `wgpu`"),
        "{:?}",
        result(&report, RuleId::R12)?.reasons
    );
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_of_wgpu_fixture_passes_r12() -> TestResult {
    let report = audit(&built(&["r12-wgpu-pass"]).await?).await?;
    let got = result(&report, RuleId::R12)?;
    assert_eq!(got.verdict, Verdict::Pass, "{:?}", got.reasons);
    for rule in [RuleId::R1, RuleId::R2, RuleId::R10] {
        assert_eq!(result(&report, rule)?.verdict, Verdict::Pass, "{rule}");
    }
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_runs_the_registered_rules_in_order() -> TestResult {
    let report = audit(&built(&[]).await?).await?;
    let ran: Vec<RuleId> = report.results.iter().map(|r| r.rule).collect();
    assert_eq!(ran, RuleId::ALL);
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn build_audit_input_reports_a_github_failure() -> TestResult {
    let fixture = built(&[]).await?;
    let checkout = Checkout::at(&fixture.path);
    let github =
        FakeGithub::with_facts(fixture.facts.clone()).failing(GithubError::Fake("down".to_owned()));
    let got = build_audit_input(
        &checkout,
        &repo_id()?,
        "main",
        &github,
        APP_ID,
        None,
        SecretScan::from_path(),
    )
    .await;
    let error = got.expect_err("GitHub failed");
    assert!(error.to_string().contains("down"), "{error}");
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_input_lists_the_tracked_files() -> TestResult {
    let fixture = built(&[]).await?;
    let checkout = Checkout::at(&fixture.path);
    let github = FakeGithub::with_facts(fixture.facts.clone());
    let input: AuditInput<'_> = build_audit_input(
        &checkout,
        &repo_id()?,
        "main",
        &github,
        APP_ID,
        None,
        SecretScan::from_path(),
    )
    .await?;
    assert!(input.files.iter().any(|f| f == "CLAUDE.md"));
    assert_eq!(input.app_id, APP_ID);
    assert!(input.plan.is_none());
    Ok(())
}

// ---- R1 ----

// AC: TU-06.2
#[tokio::test]
async fn r01_fails_when_there_is_no_readme() -> TestResult {
    fails(&["no-readme"], RuleId::R1, &["README"]).await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r01_fails_when_the_readme_is_empty() -> TestResult {
    fails(&["r01-empty-readme"], RuleId::R1, &["README.md", "empty"]).await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r01_passes_with_a_readme_without_an_extension() -> TestResult {
    let report = audit(&built(&["r01-bare-readme"]).await?).await?;
    assert_eq!(result(&report, RuleId::R1)?.verdict, Verdict::Pass);
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r01_fails_when_there_is_no_claude_md() -> TestResult {
    fails(&["r01-no-claude-md"], RuleId::R1, &["CLAUDE.md"]).await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r01_fails_when_claude_md_is_empty() -> TestResult {
    fails(
        &["r01-empty-claude-md"],
        RuleId::R1,
        &["CLAUDE.md", "empty"],
    )
    .await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r01_fails_when_claude_md_lacks_a_check_command() -> TestResult {
    fails(
        &["r01-claude-md-lacks-command"],
        RuleId::R1,
        &["CLAUDE.md", "pnpm --dir web test", "`web`"],
    )
    .await?;
    Ok(())
}

// ---- R2 ----

// AC: TU-06.2
#[tokio::test]
async fn r02_fails_when_the_file_is_missing() -> TestResult {
    fails(
        &["r02-no-checks-file"],
        RuleId::R2,
        &[".loom/checks.toml", "missing"],
    )
    .await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r02_fails_when_the_file_does_not_parse() -> TestResult {
    fails(&["r02-unparseable"], RuleId::R2, &[".loom/checks.toml"]).await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r02_fails_when_no_check_is_declared() -> TestResult {
    fails(&["r02-no-check"], RuleId::R2, &["no `[[check]]`"]).await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r02_fails_when_two_checks_share_a_name() -> TestResult {
    fails(&["r02-duplicate-name"], RuleId::R2, &["`rust`", "twice"]).await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r02_fails_when_a_name_is_empty() -> TestResult {
    fails(&["r02-empty-name"], RuleId::R2, &["empty name"]).await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r02_fails_when_a_name_is_a_loom_check() -> TestResult {
    fails(
        &["r02-loom-check-name"],
        RuleId::R2,
        &["`loom-review`", "Loom check"],
    )
    .await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r02_fails_when_a_command_is_empty() -> TestResult {
    fails(
        &["r02-empty-command"],
        RuleId::R2,
        &["`web`", "empty command"],
    )
    .await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r02_fails_when_a_declared_check_has_no_check_run() -> TestResult {
    let mut fixture = built(&[]).await?;
    fixture.facts.check_runs.retain(|run| run.name != "web");
    let report = audit(&fixture).await?;
    assert_fails(&report, RuleId::R2, &["`web`", "no check run"])?;
    Ok(())
}

// ---- R9 ----

// AC: TU-06.2
#[tokio::test]
async fn r09_fails_when_there_is_no_toolchain_file() -> TestResult {
    fails(&["r09-no-toolchain"], RuleId::R9, &["rust-toolchain"]).await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r09_fails_when_toolchain_is_stable() -> TestResult {
    fails(
        &["r09-stable-toolchain"],
        RuleId::R9,
        &["rust-toolchain.toml", "`stable`"],
    )
    .await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r09_fails_when_cargo_lock_is_not_tracked() -> TestResult {
    fails(&["r09-no-cargo-lock"], RuleId::R9, &["Cargo.lock"]).await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r09_fails_when_a_node_package_has_no_lockfile() -> TestResult {
    fails(
        &["r09-no-node-lockfile"],
        RuleId::R9,
        &["web/package.json", "lockfile"],
    )
    .await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r09_fails_when_package_manager_is_missing() -> TestResult {
    fails(
        &["r09-no-package-manager"],
        RuleId::R9,
        &["web/package.json", "packageManager"],
    )
    .await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r09_fails_when_package_manager_is_not_exact() -> TestResult {
    fails(
        &["r09-loose-package-manager"],
        RuleId::R9,
        &["packageManager", "pnpm@10"],
    )
    .await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r09_fails_when_node_is_not_pinned_exactly() -> TestResult {
    fails(
        &["r09-node-unpinned"],
        RuleId::R9,
        &["web/package.json", "Node"],
    )
    .await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r09_passes_with_a_note_when_there_is_no_known_ecosystem() -> TestResult {
    let report = audit(&built(&["r09-no-ecosystem"]).await?).await?;
    let got = result(&report, RuleId::R9)?;
    assert_eq!(got.verdict, Verdict::Pass, "{:?}", got.reasons);
    assert_eq!(got.reasons, ["no known ecosystem"]);
    Ok(())
}

// ---- R10 ----

/// A fake AWS access key, joined from pieces so that no commit of this repository holds it.
fn fake_secret() -> String {
    ["AKIA", "QYLPMN5HHHFPZAM2"].concat()
}

fn secret_line() -> String {
    format!("aws_access_key_id = \"{}\"\n", fake_secret())
}

// AC: TU-06.2
#[tokio::test]
async fn r10_fails_when_no_check_has_the_secrets_role() -> TestResult {
    fails(&["r10-no-secrets-role"], RuleId::R10, &["secrets"]).await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r10_fails_when_gitleaks_finds_a_secret() -> TestResult {
    let line = secret_line();
    let fixture = Fixture::build_with("pass", &[], &[("config/settings.txt", &line)]).await?;
    let report = audit(&fixture).await?;
    assert_fails(
        &report,
        RuleId::R10,
        &["config/settings.txt", "line 1", "aws"],
    )?;
    let got = result(&report, RuleId::R10)?;
    assert!(
        got.reasons.iter().all(|r| !r.contains(&fake_secret())),
        "the secret is in a reason: {:?}",
        got.reasons
    );
    assert!(
        got.reasons.iter().any(|r| r.contains(&fixture.head[..7])),
        "no commit: {:?}",
        got.reasons
    );
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r10_scans_paths_gitattributes_keep_out_of_an_archive() -> TestResult {
    // `export-ignore` keeps a path out of `git archive`; the scan reads every tracked file.
    let line = secret_line();
    let attributes = "config export-ignore\nconfig/** export-ignore\n* export-subst\n";
    let fixture = Fixture::build_with(
        "pass",
        &[],
        &[
            ("config/settings.txt", &line),
            (".gitattributes", attributes),
        ],
    )
    .await?;
    let report = audit(&fixture).await?;
    assert_fails(&report, RuleId::R10, &["config/settings.txt", "line 1"])?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r10_honours_the_repos_own_gitleaks_config() -> TestResult {
    // The repo's `.gitleaks.toml` allows the path; gitleaks reads it from the scanned tree.
    let allow = "[extend]\nuseDefault = true\n\n[allowlist]\npaths = ['''config/.*''']\n";
    let line = secret_line();
    let fixture = Fixture::build_with(
        "pass",
        &[],
        &[("config/settings.txt", &line), (".gitleaks.toml", allow)],
    )
    .await?;
    let report = audit(&fixture).await?;
    assert_eq!(
        result(&report, RuleId::R10)?.verdict,
        Verdict::Pass,
        "{:?}",
        result(&report, RuleId::R10)?.reasons
    );
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r10_fails_with_a_reason_when_gitleaks_is_missing() -> TestResult {
    let fixture = built(&[]).await?;
    let scan = SecretScan {
        gitleaks: PathBuf::from("no-such-gitleaks-binary"),
    };
    let report = audit_with(&fixture, scan).await?;
    assert_fails(
        &report,
        RuleId::R10,
        &["gitleaks", "no-such-gitleaks-binary"],
    )?;
    // A scan that could not run judged nothing: it is no violation a pull request can fix.
    assert!(result(&report, RuleId::R10)?.is_unjudged());
    assert_eq!(report.unjudged(), [RuleId::R10]);
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r10_reports_gitleaks_own_error_when_its_config_does_not_parse() -> TestResult {
    // gitleaks exits 1 on a fatal error too: the reason is its error, not a missing report.
    let fixture =
        Fixture::build_with("pass", &[], &[(".gitleaks.toml", "this is [[ not toml\n")]).await?;
    let report = audit(&fixture).await?;
    assert!(result(&report, RuleId::R10)?.is_unjudged());
    assert_fails(&report, RuleId::R10, &["gitleaks failed", "config"])?;
    let reasons: Vec<String> = result(&report, RuleId::R10)?.shown_reasons().collect();
    assert!(
        reasons.iter().all(|r| !r.contains("gitleaks' report")),
        "a missing report is blamed: {reasons:?}"
    );
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn a_real_violation_is_judged() -> TestResult {
    let report = audit(&built(&["r10-no-secrets-role"]).await?).await?;
    assert_fails(&report, RuleId::R10, &["secrets"])?;
    assert!(!result(&report, RuleId::R10)?.is_unjudged());
    assert!(report.unjudged().is_empty(), "{:?}", report.unjudged());
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn a_real_violation_stays_judged_when_gitleaks_cannot_run() -> TestResult {
    let fixture = built(&["r10-no-secrets-role"]).await?;
    let scan = SecretScan {
        gitleaks: PathBuf::from("no-such-gitleaks-binary"),
    };
    let report = audit_with(&fixture, scan).await?;
    let got = result(&report, RuleId::R10)?;
    assert_eq!(got.verdict, Verdict::Fail);
    assert!(!got.is_unjudged(), "the missing role is a judged violation");
    assert!(report.unjudged().is_empty(), "{:?}", report.unjudged());
    assert!(
        got.reasons
            .iter()
            .any(|r| r.contains("roles = [\"secrets\"]")),
        "{:?}",
        got.reasons
    );
    assert!(
        got.errors()
            .iter()
            .any(|e| e.contains("no-such-gitleaks-binary")),
        "{:?}",
        got.errors()
    );
    // The judged report keeps the violation and drops the error.
    let judged = report.judged();
    let r10 = result(&judged, RuleId::R10)?;
    assert_eq!(r10.verdict, Verdict::Fail);
    assert!(r10.errors().is_empty(), "{:?}", r10.errors());
    Ok(())
}

// ---- R11 ----

// AC: TU-06.2
#[tokio::test]
async fn r11_fails_when_a_check_concluded_failure() -> TestResult {
    let mut fixture = built(&[]).await?;
    fixture.facts.check_runs[0].conclusion = Some("failure".to_owned());
    let report = audit(&fixture).await?;
    assert_fails(
        &report,
        RuleId::R11,
        &["`rust`", "failure", "https://example.invalid/runs/1"],
    )?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r11_fails_for_each_conclusion_that_is_not_a_success() -> TestResult {
    for conclusion in ["timed_out", "cancelled", "action_required"] {
        let mut fixture = built(&[]).await?;
        fixture.facts.check_runs[1].conclusion = Some(conclusion.to_owned());
        let report = audit(&fixture).await?;
        assert_fails(&report, RuleId::R11, &["`web`", conclusion])?;
    }
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r11_passes_for_neutral_and_skipped() -> TestResult {
    let mut fixture = built(&[]).await?;
    fixture.facts.check_runs[0].conclusion = Some("neutral".to_owned());
    fixture.facts.check_runs[1].conclusion = Some("skipped".to_owned());
    let report = audit(&fixture).await?;
    assert_eq!(result(&report, RuleId::R11)?.verdict, Verdict::Pass);
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r11_judges_the_latest_run_of_a_check() -> TestResult {
    let mut fixture = built(&[]).await?;
    let mut older = fixture.facts.check_runs[0].clone();
    older.conclusion = Some("failure".to_owned());
    fixture.facts.check_runs.insert(0, older);
    let report = audit(&fixture).await?;
    assert_eq!(result(&report, RuleId::R11)?.verdict, Verdict::Pass);
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r11_in_progress_is_reported_not_failed() -> TestResult {
    let mut fixture = built(&[]).await?;
    fixture.facts.check_runs[0].status = "in_progress".to_owned();
    fixture.facts.check_runs[0].conclusion = None;
    let report = audit(&fixture).await?;
    let got = result(&report, RuleId::R11)?;
    assert_eq!(got.verdict, Verdict::Pass, "{:?}", got.reasons);
    assert!(
        got.reasons
            .iter()
            .any(|r| r.contains("`rust`") && r.contains("in progress")),
        "{:?}",
        got.reasons
    );
    Ok(())
}

// ---- R12 ----

// AC: TU-06.2
#[tokio::test]
async fn r12_fails_when_no_scheduled_gpu_entry() -> TestResult {
    fails(
        &["r12-wgpu-pass", "r12-no-scheduled"],
        RuleId::R12,
        &["[[scheduled]]", "gpu"],
    )
    .await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r12_fails_when_no_software_renderer_check() -> TestResult {
    fails(
        &["r12-wgpu-pass", "r12-no-software-renderer"],
        RuleId::R12,
        &["software-renderer"],
    )
    .await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r12_fails_when_no_gpu_test() -> TestResult {
    fails(
        &["r12-wgpu-pass", "r12-no-gpu-test"],
        RuleId::R12,
        &["`gpu_`"],
    )
    .await?;
    Ok(())
}

// Whoever may push may push a tag named `main`: the audit judges the branch.
// AC: TU-06.1
#[tokio::test]
async fn a_tag_named_as_the_branch_is_not_what_is_audited() -> TestResult {
    let fixture = built(&["r12-wgpu-pass"]).await?;
    let tag = std::process::Command::new("git")
        .current_dir(&fixture.path)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.test"])
        .args([
            "commit-tree",
            "-m",
            "empty",
            "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        ])
        .output()?;
    let empty = String::from_utf8(tag.stdout)?.trim().to_owned();
    assert_eq!(empty.len(), 40, "{}", String::from_utf8_lossy(&tag.stderr));
    let made = std::process::Command::new("git")
        .current_dir(&fixture.path)
        .args(["tag", "main", &empty])
        .status()?;
    assert!(made.success());
    // `audit_with` asserts that the branch's head was judged.
    audit(&fixture).await.map(drop)
}
