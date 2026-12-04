//! `loom audit`: the library entry with fakes, and the binary for its wiring.

#[expect(dead_code, reason = "each test binary uses part of the shared fixture")]
mod gate_fixture;

use std::sync::Arc;

use clap::Parser;
use gate_fixture::{Repo, Res, deps, facts};
use loom::audit_cmd;
use loom::cli::{AuditArgs, Cli, Command};
use loom::gate_deps::NoStore;
use loom_gate::audit::AUDIT_RULES;
use loom_gate::ports::GithubError;
use loom_gate::testing::FakeGithub;

fn parse(argv: &[&str]) -> Res<AuditArgs> {
    match Cli::try_parse_from(argv)?.command {
        Some(Command::Audit(parsed)) => Ok(parsed),
        other => Err(format!("not an audit: {other:?}").into()),
    }
}

fn args(extra: &[&str]) -> Res<AuditArgs> {
    let mut argv = vec!["loom", "audit", "acme/pass"];
    argv.extend_from_slice(extra);
    parse(&argv)
}

/// The exit code (or the error chain) and the stdout of an audit of the fixture.
async fn audit(
    extra: &[&str],
    github: FakeGithub,
    repo: &Repo,
) -> Res<(Result<u8, String>, String)> {
    let data = tempfile::tempdir()?;
    let github = Arc::new(github);
    let deps = deps(repo, &github, data.path());
    let mut out = Vec::new();
    let code = audit_cmd::run(&args(extra)?, &deps, &mut out)
        .await
        .map_err(|e| format!("{e:#}"));
    Ok((code, String::from_utf8(out)?))
}

// AC: TU-06.2
#[test]
fn audit_parses_its_flags() -> Res<()> {
    let a = args(&["--plan", "p", "--data-dir", "d", "--json"])?;
    assert_eq!(a.repo, "acme/pass");
    assert!(a.json);
    assert_eq!(a.plan.as_deref(), Some(std::path::Path::new("p")));
    assert!(Cli::try_parse_from(["loom", "audit"]).is_err());
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_cli_exit_0_on_pass_fixture() -> Res<()> {
    let repo = Repo::pass()?;
    let (code, out) = audit(&[], FakeGithub::with_facts(facts()?), &repo).await?;
    assert_eq!(code, Ok(0), "{out}");
    assert!(out.contains("R1"), "{out}");
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_cli_exit_1_names_rule() -> Res<()> {
    let repo = Repo::pass()?;
    let mut f = facts()?;
    f.protection.exists = false;
    let (code, out) = audit(&[], FakeGithub::with_facts(f), &repo).await?;
    assert_eq!(code, Ok(1), "{out}");
    assert!(out.contains("R3") && out.contains("FAIL"), "{out}");
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_cli_exit_2_on_unreadable_repo() -> Res<()> {
    let repo = Repo::pass()?;
    let gone = repo.dir.path().join("gone");
    let data = tempfile::tempdir()?;
    let github = Arc::new(FakeGithub::with_facts(facts()?));
    let mut d = deps(&repo, &github, data.path());
    d.clone_url = Some(gone.to_string_lossy().into_owned());
    let result = audit_cmd::run(&args(&[])?, &d, &mut Vec::new()).await;
    let message = format!("{:#}", result.err().ok_or("expected an error")?);
    assert!(message.contains("acme/pass"), "{message}");
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_cli_not_installed_names_the_repo() -> Res<()> {
    let repo = Repo::pass()?;
    let not_installed = GithubError::NotInstalled {
        repo: "acme/pass".parse()?,
    };
    let (code, _) = audit(&[], FakeGithub::default().failing(not_installed), &repo).await?;
    let message = code.err().ok_or("expected an error")?;
    assert!(
        message.contains("not installed") && message.contains("acme/pass"),
        "{message}"
    );
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_cli_json_has_every_rule() -> Res<()> {
    let repo = Repo::pass()?;
    let (code, out) = audit(&["--json"], FakeGithub::with_facts(facts()?), &repo).await?;
    assert_eq!(code, Ok(0), "{out}");
    let report: loom_gate::report::Report = serde_json::from_str(&out)?;
    let ids: Vec<_> = report.results.iter().map(|r| r.rule).collect();
    let expected: Vec<_> = AUDIT_RULES.iter().map(|r| r.id()).collect();
    assert_eq!(ids, expected);
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_cli_with_a_plan_reads_the_component() -> Res<()> {
    let repo = Repo::pass()?;
    let plan = gate_fixture::planning_root();
    let plan = plan.to_string_lossy().into_owned();
    let data = tempfile::tempdir()?;
    let github = Arc::new(FakeGithub::with_facts(facts()?));
    let d = deps(&repo, &github, data.path());
    // With `--plan` the repo is a component id; `pass` is one.
    let a = parse(&["loom", "audit", "pass", "--plan", plan.as_str(), "--json"])?;
    let mut out = Vec::new();
    let code = audit_cmd::run(&a, &d, &mut out).await?;
    assert!(code <= 1, "{}", String::from_utf8_lossy(&out));
    let a = parse(&["loom", "audit", "nope", "--plan", plan.as_str()])?;
    let err = audit_cmd::run(&a, &d, &mut Vec::new()).await;
    let message = format!("{:#}", err.err().ok_or("expected an error")?);
    assert!(message.contains("nope"), "{message}");
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_cli_with_a_plan_and_no_state_store_fails_instead_of_skipping_r4() -> Res<()> {
    let repo = Repo::pass()?;
    let plan = gate_fixture::planning_root();
    let plan = plan.to_string_lossy().into_owned();
    let data = tempfile::tempdir()?;
    let github = Arc::new(FakeGithub::with_facts(facts()?));
    let mut d = deps(&repo, &github, data.path());
    d.merged = Arc::new(NoStore);
    let a = parse(&["loom", "audit", "pass", "--plan", plan.as_str()])?;
    let mut out = Vec::new();
    let err = audit_cmd::run(&a, &d, &mut out).await;
    let message = format!("{:#}", err.err().ok_or("expected an error, not a report")?);
    assert!(
        message.contains("LOOM_DATABASE_URL") && message.contains("R4"),
        "{message}"
    );
    assert!(
        out.is_empty(),
        "no report: {}",
        String::from_utf8_lossy(&out)
    );
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_cli_without_app_config_exits_2() -> Res<()> {
    let result = audit_cmd::execute(&args(&[])?, &|_| None, &mut Vec::new()).await;
    let message = format!("{:#}", result.err().ok_or("expected an error")?);
    assert!(message.contains("acme/pass"), "{message}");
    assert!(message.contains("LOOM_GITHUB_APP_ID"), "{message}");
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_cli_missing_key_file_names_the_path_not_the_key() -> Res<()> {
    let env = |name: &str| match name {
        "LOOM_GITHUB_APP_ID" => Some("7".to_owned()),
        "LOOM_GITHUB_APP_KEY_FILE" => Some("/no/such/key.pem".to_owned()),
        _ => None,
    };
    let result = audit_cmd::execute(&args(&[])?, &env, &mut Vec::new()).await;
    let message = format!("{:#}", result.err().ok_or("expected an error")?);
    assert!(
        message.contains("acme/pass") && message.contains("key.pem"),
        "{message}"
    );
    Ok(())
}

// AC: TU-06.2
#[test]
fn the_binary_has_help_and_exits_2_without_the_app() -> Res<()> {
    let bin = env!("CARGO_BIN_EXE_loom");
    let help = std::process::Command::new(bin)
        .args(["audit", "--help"])
        .output()?;
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("--json"));
    let out = std::process::Command::new(bin)
        .args(["audit", "acme/pass"])
        .env_remove("LOOM_GITHUB_APP_ID")
        .env_remove("LOOM_GITHUB_APP_KEY_FILE")
        .output()?;
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("acme/pass") && err.contains("LOOM_GITHUB_APP_ID"),
        "{err}"
    );
    Ok(())
}
