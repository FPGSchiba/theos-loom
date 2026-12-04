//! The audit's rules R3 to R8 over fixture repositories and the fixture planning repo.

#[expect(
    dead_code,
    reason = "this binary needs the repository builder, not the pull request one"
)]
mod support;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use loom_gate::audit::{PlanContext, SecretScan, build_audit_input, run_audit};
use loom_gate::ports::GithubFacts;
use loom_gate::repo::{Checkout, RepoId};
use loom_gate::report::{Report, RuleId, RuleResult, Verdict};
use loom_gate::testing::FakeGithub;
use support::Fixture;

type Res<T> = Result<T, Box<dyn std::error::Error>>;
type TestResult = Res<()>;

const APP_ID: u64 = 424_242;

fn planning_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/planning")
}

/// The fixture planning repo, copied to a temporary folder, with `component.toml` replaced when
/// `component_toml` is given.
fn planning_copy(component_toml: Option<&str>) -> Res<(tempfile::TempDir, PathBuf)> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("planning");
    copy_dir(&planning_dir(), &root)?;
    if let Some(text) = component_toml {
        fs::write(root.join("components/pass/component.toml"), text)?;
    }
    Ok((dir, root))
}

fn copy_dir(from: &Path, to: &Path) -> Res<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn component_toml(forbidden: &str) -> String {
    format!(
        "format = 1\n\n[component]\nid = \"pass\"\nname = \"Pass\"\nrepo = \"git@example.com:acme/pass.git\"\ndefault_branch = \"main\"\nforbidden_paths = {forbidden}\n"
    )
}

/// Audits `branch` of the repository at `path` with the fake GitHub `facts`.
async fn audit_branch(
    path: &Path,
    facts: &GithubFacts,
    branch: &str,
    plan_root: Option<&Path>,
    merged: &[&str],
) -> Res<Report> {
    let repo = plan_root.map(loom_plan::read).transpose()?;
    let plan = repo.as_ref().map(|repo| PlanContext {
        repo,
        component: "pass".to_owned(),
        merged_stories: merged
            .iter()
            .map(|s| (*s).to_owned())
            .collect::<BTreeSet<_>>(),
    });
    let checkout = Checkout::at(path);
    let github = FakeGithub::with_facts(facts.clone());
    let id: RepoId = "acme/pass".parse()?;
    let input = build_audit_input(
        &checkout,
        &id,
        branch,
        &github,
        APP_ID,
        plan,
        SecretScan::from_path(),
    )
    .await?;
    Ok(run_audit(&input).await)
}

async fn audit_of(fixture: &Fixture, plan_root: Option<&Path>, merged: &[&str]) -> Res<Report> {
    audit_branch(&fixture.path, &fixture.facts, "main", plan_root, merged).await
}

/// The audit with the fixture planning repo, ED-1 merged.
async fn audit_planned(fixture: &Fixture) -> Res<Report> {
    audit_of(fixture, Some(&planning_dir()), &["ED-1"]).await
}

async fn audit_plain(fixture: &Fixture) -> Res<Report> {
    audit_of(fixture, None, &[]).await
}

async fn built(overlays: &[&str]) -> Res<Fixture> {
    Ok(Fixture::build("pass", overlays).await?)
}

async fn built_with(extra: &[(&str, &str)]) -> Res<Fixture> {
    Ok(Fixture::build_with("pass", &[], extra).await?)
}

fn result(report: &Report, rule: RuleId) -> Res<&RuleResult> {
    report
        .results
        .iter()
        .find(|r| r.rule == rule)
        .ok_or_else(|| format!("{rule} did not run").into())
}

fn assert_passes(report: &Report, rule: RuleId) -> TestResult {
    let got = result(report, rule)?;
    assert_eq!(got.verdict, Verdict::Pass, "{rule}: {:?}", got.reasons);
    Ok(())
}

/// Asserts `rule` failed and one reason holds every one of `needles`.
fn assert_fails(report: &Report, rule: RuleId, needles: &[&str]) -> TestResult {
    let got = result(report, rule)?;
    assert_eq!(got.verdict, Verdict::Fail, "{rule}: {:?}", got.reasons);
    assert!(
        got.reasons
            .iter()
            .any(|reason| needles.iter().all(|n| reason.contains(n))),
        "{rule}: no reason has {needles:?}: {:?}",
        got.reasons
    );
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn pass_fixture_passes_r3_to_r8() -> TestResult {
    let report = audit_planned(&built(&[]).await?).await?;
    for rule in [
        RuleId::R3,
        RuleId::R4,
        RuleId::R5,
        RuleId::R6,
        RuleId::R7,
        RuleId::R8,
    ] {
        assert_passes(&report, rule)?;
    }
    Ok(())
}

// AC: TU-06.2
#[test]
fn the_fixture_planning_repo_reads_without_findings() -> TestResult {
    let repo = loom_plan::read(&planning_dir())?;
    assert!(repo.read_findings.is_empty(), "{:?}", repo.read_findings);
    let errors: Vec<_> = loom_plan::check(&repo)
        .into_iter()
        .filter(|f| f.severity == loom_plan::Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
    Ok(())
}

// ---- R3 ----

/// The pass fixture's facts changed by `change`, audited.
async fn r03_with(change: impl FnOnce(&mut GithubFacts)) -> Res<Report> {
    let mut fixture = built(&[]).await?;
    change(&mut fixture.facts);
    audit_plain(&fixture).await
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_no_protection() -> TestResult {
    let report = r03_with(|f| f.protection.exists = false).await?;
    assert_fails(&report, RuleId::R3, &["no protection", "default branch"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_a_declared_check_is_not_required() -> TestResult {
    let report = r03_with(|f| f.protection.required_checks.retain(|c| c.context != "web")).await?;
    assert_fails(&report, RuleId::R3, &["`web`", "required"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_a_loom_check_is_not_required() -> TestResult {
    let report = r03_with(|f| {
        f.protection
            .required_checks
            .retain(|c| c.context != "loom-review");
    })
    .await?;
    assert_fails(&report, RuleId::R3, &["`loom-review`", "required"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_loom_check_pinned_to_another_app() -> TestResult {
    let report = r03_with(|f| {
        for check in &mut f.protection.required_checks {
            if check.context == "loom-contract" {
                check.app_id = Some(7);
            }
        }
    })
    .await?;
    assert_fails(&report, RuleId::R3, &["`loom-contract`", "424242", "7"])?;
    let report = r03_with(|f| {
        for check in &mut f.protection.required_checks {
            if check.context == "loom-approval" {
                check.app_id = None;
            }
        }
    })
    .await?;
    assert_fails(&report, RuleId::R3, &["`loom-approval`", "424242"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_strict_checks_are_off() -> TestResult {
    let fixture = built(&["unstrict"]).await?;
    let report = audit_plain(&fixture).await?;
    assert_fails(&report, RuleId::R3, &["strict", "up to date"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_pull_requests_are_not_required() -> TestResult {
    let report = r03_with(|f| f.protection.pull_request_required = false).await?;
    assert_fails(&report, RuleId::R3, &["pull request"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_force_pushes_are_allowed() -> TestResult {
    let report = r03_with(|f| f.protection.force_push_blocked = false).await?;
    assert_fails(&report, RuleId::R3, &["force push"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_deletion_is_allowed() -> TestResult {
    let report = r03_with(|f| f.protection.deletion_blocked = false).await?;
    assert_fails(&report, RuleId::R3, &["deletion"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_linear_history_is_not_required() -> TestResult {
    let report = r03_with(|f| f.protection.linear_history = false).await?;
    assert_fails(&report, RuleId::R3, &["linear history"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_merge_commits_are_allowed() -> TestResult {
    let report = r03_with(|f| f.settings.allow_merge_commit = true).await?;
    assert_fails(&report, RuleId::R3, &["merge commit"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_rebase_merges_are_allowed() -> TestResult {
    let report = r03_with(|f| f.settings.allow_rebase_merge = true).await?;
    assert_fails(&report, RuleId::R3, &["rebase"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_squash_is_not_allowed() -> TestResult {
    let report = r03_with(|f| f.settings.allow_squash_merge = false).await?;
    assert_fails(&report, RuleId::R3, &["squash"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_a_ruleset_allows_another_merge_method() -> TestResult {
    let report = r03_with(|f| {
        f.protection.allowed_merge_methods = Some(vec!["squash".to_owned(), "merge".to_owned()]);
    })
    .await?;
    assert_fails(&report, RuleId::R3, &["ruleset", "merge"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_bypass_possible() -> TestResult {
    let report = r03_with(|f| f.protection.bypass_possible = true).await?;
    assert_fails(&report, RuleId::R3, &["bypass", "administrators"])
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_when_the_app_cannot_see_a_rulesets_bypass_actors() -> TestResult {
    let report = r03_with(|f| {
        f.protection.bypass_possible = true;
        f.protection.bypass_unknown = vec!["main rules".to_owned()];
    })
    .await?;
    assert_fails(
        &report,
        RuleId::R3,
        &["cannot see the bypass actors", "ruleset `main rules`"],
    )?;
    // The ruleset is the reason; the generic one about administrators is not repeated.
    assert_eq!(result(&report, RuleId::R3)?.reasons.len(), 1);
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r03_fails_with_one_reason_per_broken_setting() -> TestResult {
    let report = r03_with(|f| {
        f.protection.strict = false;
        f.protection.linear_history = false;
    })
    .await?;
    assert_eq!(result(&report, RuleId::R3)?.reasons.len(), 2);
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r03_classic_protection_only_passes() -> TestResult {
    // Classic protection never restricts merge methods: the merged view has none.
    let report = r03_with(|f| f.protection.allowed_merge_methods = None).await?;
    assert_passes(&report, RuleId::R3)
}

// AC: TU-06.2
#[tokio::test]
async fn r03_ruleset_only_passes() -> TestResult {
    let report = r03_with(|f| {
        f.protection.allowed_merge_methods = Some(vec!["squash".to_owned()]);
    })
    .await?;
    assert_passes(&report, RuleId::R3)
}

// ---- R4 ----

// AC: TU-06.2
#[tokio::test]
async fn r04_and_r07_not_applicable_without_plan() -> TestResult {
    let report = audit_plain(&built(&[]).await?).await?;
    for rule in [RuleId::R4, RuleId::R7] {
        let got = result(&report, rule)?;
        assert_eq!(got.verdict, Verdict::NotApplicable, "{rule}");
        assert!(got.reasons[0].contains("planning"), "{:?}", got.reasons);
    }
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r04_fails_when_merged_criterion_untagged() -> TestResult {
    let lib = "//! A library.\n\n/// Adds.\npub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n";
    let fixture = built_with(&[("src/lib.rs", lib)]).await?;
    let report = audit_planned(&fixture).await?;
    assert_fails(&report, RuleId::R4, &["ED-1.1", "Rust adds"])?;
    let got = result(&report, RuleId::R4)?;
    assert!(got.reasons.iter().all(|r| !r.contains("ED-1.2")), "{got:?}");
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r04_does_not_ask_for_tags_of_a_story_that_is_not_merged() -> TestResult {
    let fixture = built_with(&[("src/lib.rs", "//! A library.\n")]).await?;
    let report = audit_of(&fixture, Some(&planning_dir()), &[]).await?;
    assert_passes(&report, RuleId::R4)
}

// AC: TU-06.2
#[tokio::test]
async fn r04_fails_when_a_tag_names_an_unknown_criterion() -> TestResult {
    let extra = "// AC: ED-1.1, ED-9.9\nfn other() {}\n";
    let fixture = built_with(&[("src/other.rs", extra)]).await?;
    let report = audit_planned(&fixture).await?;
    assert_fails(&report, RuleId::R4, &["src/other.rs", "line 1", "ED-9.9"])?;
    let got = result(&report, RuleId::R4)?;
    assert!(got.reasons.iter().all(|r| !r.contains("ED-1.1")), "{got:?}");
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r04_an_epic_requirement_tag_is_unknown_when_no_epic_has_the_line() -> TestResult {
    // The fixture's initiative has no epic, so `ED-4.R2` is unknown.
    let fixture = built_with(&[("src/other.rs", "# AC: ED-4.R2\n")]).await?;
    let report = audit_planned(&fixture).await?;
    assert_fails(&report, RuleId::R4, &["ED-4.R2"])
}

// AC: TU-06.2
#[tokio::test]
async fn r04_keeps_unknown_tags_when_a_file_cannot_be_read() -> TestResult {
    let lib = "//! A library.\n\n/// Adds.\npub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n";
    let extra = "// AC: ED-9.9\nfn other() {}\n";
    let lost = "// A file whose blob the clone loses.\n";
    let fixture = built_with(&[
        ("src/lib.rs", lib),
        ("src/other.rs", extra),
        ("src/lost.rs", lost),
    ])
    .await?;
    lose_blob(&fixture.path, "src/lost.rs")?;
    let report = audit_planned(&fixture).await?;
    let got = result(&report, RuleId::R4)?;
    assert_eq!(got.verdict, Verdict::Fail, "{got:?}");
    assert!(!got.is_unjudged(), "the unknown tag is judged: {got:?}");
    assert!(got.reasons.iter().any(|r| r.contains("ED-9.9")), "{got:?}");
    // The lost file could hold the tag of ED-1.1: no criterion is judged untagged.
    assert!(got.reasons.iter().all(|r| !r.contains("ED-1.1")), "{got:?}");
    assert!(
        got.errors().iter().any(|e| e.contains("src/lost.rs")),
        "{got:?}"
    );
    Ok(())
}

/// Removes the loose object of `path`'s blob at `HEAD` from the repository at `repo`.
fn lose_blob(repo: &Path, path: &str) -> TestResult {
    let out = std::process::Command::new("git")
        .current_dir(repo)
        .args(["rev-parse", &format!("HEAD:{path}")])
        .output()?;
    assert!(out.status.success(), "{out:?}");
    let id = String::from_utf8(out.stdout)?.trim().to_owned();
    fs::remove_file(repo.join(".git/objects").join(&id[..2]).join(&id[2..]))?;
    Ok(())
}

// ---- R5 ----

const PROTECTED_ALL: &str =
    "protected = [\"CLAUDE.md\", \".loom/**\", \".github/**\", \"rust-toolchain.toml\"]
";

// AC: TU-06.2
#[tokio::test]
async fn r05_fails_when_the_file_is_missing() -> TestResult {
    let report = audit_plain(&built(&["no-loom"]).await?).await?;
    assert_fails(&report, RuleId::R5, &[".loom/protected.toml"])
}

// AC: TU-06.2
#[tokio::test]
async fn r05_fails_when_the_file_does_not_parse() -> TestResult {
    let fixture = built_with(&[(".loom/protected.toml", "protected = \"CLAUDE.md\"\n")]).await?;
    let report = audit_plain(&fixture).await?;
    assert_fails(&report, RuleId::R5, &[".loom/protected.toml", "protected"])
}

/// R5 over the pass fixture with `protected.toml` replaced by `text`.
async fn r05_with(text: &str) -> Res<Report> {
    audit_plain(&built_with(&[(".loom/protected.toml", text)]).await?).await
}

// AC: TU-06.2
#[tokio::test]
async fn r05_fails_when_the_loom_folder_is_unprotected() -> TestResult {
    let report = r05_with("protected = [\"CLAUDE.md\", \".github/**\"]\n").await?;
    assert_fails(&report, RuleId::R5, &[".loom/**"])
}

// AC: TU-06.2
#[tokio::test]
async fn r05_fails_when_claude_md_is_unprotected() -> TestResult {
    let report = r05_with("protected = [\".loom/**\", \".github/**\"]\n").await?;
    assert_fails(&report, RuleId::R5, &["CLAUDE.md"])
}

// AC: TU-06.2
#[tokio::test]
async fn r05_fails_when_workflows_are_unprotected() -> TestResult {
    let report = r05_with("protected = [\"CLAUDE.md\", \".loom/**\"]\n").await?;
    assert_fails(&report, RuleId::R5, &[".github/**"])
}

// AC: TU-06.2
#[tokio::test]
async fn r05_fails_when_an_except_glob_unprotects_the_loom_folder() -> TestResult {
    let report = r05_with(
        "protected = [\"CLAUDE.md\", \".loom/**\", \".github/**\"]\nexcept = [\".loom/checks.toml\"]\n",
    )
    .await?;
    assert_fails(&report, RuleId::R5, &[".loom/**"])
}

// AC: TU-06.2
#[tokio::test]
async fn r05_fails_when_only_named_files_of_the_folders_are_protected() -> TestResult {
    // The tracked `.loom/` and `.github/` files are protected; a weakening rule added later isn't.
    let report = r05_with(
        "protected = [\".loom/checks.toml\", \".loom/protected.toml\", \"CLAUDE.md\", \".github/workflows/*\"]
",
    )
    .await?;
    assert_fails(
        &report,
        RuleId::R5,
        &[".loom/**", ".loom/weakening/loom.toml"],
    )?;
    assert_fails(&report, RuleId::R5, &[".github/**", ".github/x"])
}

// AC: TU-06.2
#[tokio::test]
async fn r05_fails_when_an_except_glob_unprotects_the_weakening_folder() -> TestResult {
    let report = r05_with(
        "protected = [\"CLAUDE.md\", \".loom/**\", \".github/**\", \"rust-toolchain.toml\"]
except = [\".loom/weakening/**\"]
",
    )
    .await?;
    assert_fails(&report, RuleId::R5, &[".loom/**", ".loom/weakening/"])
}

// AC: TU-06.2
#[tokio::test]
async fn r05_fails_for_a_tracked_loom_file_the_set_leaves_out() -> TestResult {
    let protected = "protected = [\"CLAUDE.md\", \".loom/*.toml\", \".loom/weakening/**\", \".github/**\", \"rust-toolchain.toml\", \"web/tsconfig*.json\"]
";
    let fixture = built_with(&[
        (".loom/protected.toml", protected),
        (
            ".loom/notes/policy.md",
            "Notes.
",
        ),
    ])
    .await?;
    let report = audit_plain(&fixture).await?;
    assert_fails(
        &report,
        RuleId::R5,
        &[".loom/notes/policy.md", ".loom/**", "not protected"],
    )
}

// AC: TU-06.2
#[tokio::test]
async fn r05_fails_when_deny_toml_unprotected() -> TestResult {
    let fixture = built_with(&[("deny.toml", "[advisories]\n")]).await?;
    let report = audit_plain(&fixture).await?;
    assert_fails(&report, RuleId::R5, &["deny.toml", "not protected"])
}

// AC: TU-06.2
#[tokio::test]
async fn r05_fails_for_a_policy_file_anywhere_in_the_repo() -> TestResult {
    let fixture = built_with(&[
        ("crates/a/clippy.toml", "msrv = \"1.99\"\n"),
        ("web/eslint.config.mjs", "export default [];\n"),
        (".cargo/config.toml", "[build]\n"),
        ("packages/x/tsconfig.base.json", "{}\n"),
    ])
    .await?;
    let report = audit_plain(&fixture).await?;
    for path in [
        "crates/a/clippy.toml",
        "web/eslint.config.mjs",
        ".cargo/config.toml",
        "packages/x/tsconfig.base.json",
    ] {
        assert_fails(&report, RuleId::R5, &[path])?;
    }
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r05_passes_when_the_policy_files_are_protected() -> TestResult {
    let protected = "protected = [\"CLAUDE.md\", \".loom/**\", \".github/**\", \"rust-toolchain.toml\", \"deny.toml\", \"**/clippy.toml\"]\n";
    let fixture = built_with(&[
        (".loom/protected.toml", protected),
        ("deny.toml", "[advisories]\n"),
        ("crates/a/clippy.toml", "msrv = \"1.99\"\n"),
    ])
    .await?;
    let report = audit_plain(&fixture).await?;
    assert_passes(&report, RuleId::R5)
}

// AC: TU-06.2
#[tokio::test]
async fn r05_fails_when_workspace_lints_are_unprotected() -> TestResult {
    let fixture = built(&["workspace-lints"]).await?;
    let report = audit_plain(&fixture).await?;
    assert_fails(&report, RuleId::R5, &["workspace.lints", "Cargo.toml"])
}

// AC: TU-06.2
#[tokio::test]
async fn r05_passes_when_workspace_lints_are_a_protected_table() -> TestResult {
    let protected = format!(
        "{PROTECTED_ALL}\n[[tables]]\nfile = \"Cargo.toml\"\ntable = \"workspace.lints\"\n"
    );
    let fixture = Fixture::build_with(
        "pass",
        &["workspace-lints"],
        &[(".loom/protected.toml", &protected)],
    )
    .await?;
    let report = audit_plain(&fixture).await?;
    assert_passes(&report, RuleId::R5)
}

// AC: TU-06.2
#[tokio::test]
async fn r05_passes_when_the_whole_cargo_toml_is_protected() -> TestResult {
    let protected = "protected = [\"CLAUDE.md\", \".loom/**\", \".github/**\", \"rust-toolchain.toml\", \"Cargo.toml\"]\n";
    let fixture = Fixture::build_with(
        "pass",
        &["workspace-lints"],
        &[(".loom/protected.toml", protected)],
    )
    .await?;
    let report = audit_plain(&fixture).await?;
    assert_passes(&report, RuleId::R5)
}

// ---- R6 ----

async fn r06(extra: &[(&str, &str)]) -> Res<Report> {
    audit_plain(&built_with(extra).await?).await
}

const RULE_OK: &str = "id: no-todo\nlanguage: rust\nrule:\n  pattern: todo!()\nmessage: no todo\nmetadata:\n  loom-ratchet: no-more\n";

// AC: TU-06.2
#[tokio::test]
async fn r06_passes_with_a_valid_rule_file_and_threshold() -> TestResult {
    let loom = "format = 1\ndisable = [\"ts-skip\"]\n\n[[threshold]]\nfile = \"gate/thresholds.toml\"\npointer = \"/floor/core\"\nweaker = \"lower\"\n";
    let report = r06(&[
        (".loom/weakening/todo.yml", RULE_OK),
        (".loom/weakening/loom.toml", loom),
        ("gate/thresholds.toml", "[floor]\ncore = 80\n"),
    ])
    .await?;
    assert_passes(&report, RuleId::R6)
}

// AC: TU-06.2
#[tokio::test]
async fn r06_fails_when_a_rule_file_does_not_parse() -> TestResult {
    let report = r06(&[(".loom/weakening/bad.yml", "id: [unclosed\n")]).await?;
    assert_fails(&report, RuleId::R6, &[".loom/weakening/bad.yml"])
}

// AC: TU-06.2
#[tokio::test]
async fn r06_fails_when_a_rule_lacks_loom_ratchet() -> TestResult {
    let rule = "id: no-todo\nlanguage: rust\nrule:\n  pattern: todo!()\n";
    let report = r06(&[(".loom/weakening/todo.yml", rule)]).await?;
    assert_fails(
        &report,
        RuleId::R6,
        &[".loom/weakening/todo.yml", "loom-ratchet"],
    )
}

// AC: TU-06.2
#[tokio::test]
async fn r06_fails_when_a_rule_names_an_unsupported_language() -> TestResult {
    let rule = "id: no-print\nlanguage: python\nrule:\n  pattern: print($A)\nmetadata:\n  loom-ratchet: no-more\n";
    let report = r06(&[(".loom/weakening/py.yml", rule)]).await?;
    assert_fails(&report, RuleId::R6, &[".loom/weakening/py.yml", "python"])
}

// AC: TU-06.2
#[tokio::test]
async fn r06_fails_when_loom_toml_does_not_parse() -> TestResult {
    let report = r06(&[(
        ".loom/weakening/loom.toml",
        "format = 1\ndisable = \"ts-skip\"\n",
    )])
    .await?;
    assert_fails(&report, RuleId::R6, &["loom.toml", "line 2"])
}

// AC: TU-06.2
#[tokio::test]
async fn r06_fails_when_disable_names_unknown_rule() -> TestResult {
    let report = r06(&[(
        ".loom/weakening/loom.toml",
        "format = 1\ndisable = [\"ts-skip\", \"no-such-rule\"]\n",
    )])
    .await?;
    assert_fails(&report, RuleId::R6, &["`no-such-rule`", "disable"])?;
    let got = result(&report, RuleId::R6)?;
    assert!(
        got.reasons.iter().all(|r| !r.contains("`ts-skip`")),
        "{got:?}"
    );
    Ok(())
}

const THRESHOLD: &str = "format = 1\n\n[[threshold]]\nfile = \"gate/thresholds.toml\"\npointer = \"/floor/core\"\nweaker = \"lower\"\n";

// AC: TU-06.2
#[tokio::test]
async fn r06_fails_when_a_threshold_file_is_missing() -> TestResult {
    let report = r06(&[(".loom/weakening/loom.toml", THRESHOLD)]).await?;
    assert_fails(&report, RuleId::R6, &["gate/thresholds.toml", "missing"])
}

// AC: TU-06.2
#[tokio::test]
async fn r06_fails_when_a_threshold_pointer_does_not_resolve() -> TestResult {
    let report = r06(&[
        (".loom/weakening/loom.toml", THRESHOLD),
        ("gate/thresholds.toml", "[floor]\nother = 80\n"),
    ])
    .await?;
    assert_fails(&report, RuleId::R6, &["/floor/core", "resolve"])
}

// AC: TU-06.2
#[tokio::test]
async fn r06_fails_when_a_threshold_is_not_a_number() -> TestResult {
    let report = r06(&[
        (".loom/weakening/loom.toml", THRESHOLD),
        ("gate/thresholds.toml", "[floor]\ncore = \"high\"\n"),
    ])
    .await?;
    assert_fails(&report, RuleId::R6, &["/floor/core", "number"])
}

// ---- R7 ----

// AC: TU-06.2
#[tokio::test]
async fn r07_fails_when_glob_matches_nothing() -> TestResult {
    let (_keep, root) = planning_copy(Some(&component_toml("[\"Cargo.lock\", \"secrets/**\"]")))?;
    let report = audit_of(&built(&[]).await?, Some(&root), &["ED-1"]).await?;
    assert_fails(&report, RuleId::R7, &["secrets/**", "matches no"])?;
    let got = result(&report, RuleId::R7)?;
    assert!(
        got.reasons.iter().all(|r| !r.contains("`Cargo.lock`")),
        "{got:?}"
    );
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn r07_fails_when_glob_does_not_compile() -> TestResult {
    let (_keep, root) = planning_copy(Some(&component_toml("[\"[unclosed\"]")))?;
    let report = audit_of(&built(&[]).await?, Some(&root), &["ED-1"]).await?;
    assert_fails(&report, RuleId::R7, &["[unclosed", "glob"])
}

// AC: TU-06.2
#[tokio::test]
async fn r07_passes_without_forbidden_paths() -> TestResult {
    let (_keep, root) = planning_copy(Some(&component_toml("[]")))?;
    let report = audit_of(&built(&[]).await?, Some(&root), &["ED-1"]).await?;
    assert_passes(&report, RuleId::R7)
}

// AC: TU-06.2
#[tokio::test]
async fn r07_a_star_glob_stays_inside_a_folder() -> TestResult {
    // `*.rs` has no file at the root; `src/**/*.rs` has.
    let (_keep, root) = planning_copy(Some(&component_toml("[\"*.rs\"]")))?;
    let report = audit_of(&built(&[]).await?, Some(&root), &["ED-1"]).await?;
    assert_fails(&report, RuleId::R7, &["*.rs"])?;
    let (_keep, root) = planning_copy(Some(&component_toml("[\"src/**/*.rs\"]")))?;
    let report = audit_of(&built(&[]).await?, Some(&root), &["ED-1"]).await?;
    assert_passes(&report, RuleId::R7)
}

// AC: TU-06.2
#[tokio::test]
async fn r07_fails_when_the_component_is_not_in_the_planning_repo() -> TestResult {
    let (_keep, root) = planning_copy(None)?;
    fs::remove_dir_all(root.join("components/pass"))?;
    let report = audit_of(&built(&[]).await?, Some(&root), &[]).await?;
    assert_fails(&report, RuleId::R7, &["`pass`", "planning repo"])
}

// ---- R8 ----

// AC: TU-06.2
#[tokio::test]
async fn r08_fails_when_recent_commit_not_conventional() -> TestResult {
    let pr = Fixture::pr(&[], &[], &["Fix the thing"]).await?;
    let report = audit_branch(&pr.path, &pr.facts, "head", None, &[]).await?;
    assert_fails(&report, RuleId::R8, &["Fix the thing", &pr.head[..7]])
}

// AC: TU-06.2
#[tokio::test]
async fn r08_passes_when_every_recent_commit_is_conventional() -> TestResult {
    let pr = Fixture::pr(&[], &[], &["feat(gate): add a rule", "fix: repair it"]).await?;
    let report = audit_branch(&pr.path, &pr.facts, "head", None, &[]).await?;
    assert_passes(&report, RuleId::R8)
}
