//! `loom contract`: the library entry with fakes.

#[expect(dead_code, reason = "each test binary uses part of the shared fixture")]
mod gate_fixture;

use std::sync::Arc;

use clap::Parser;
use gate_fixture::{Repo, Res, deps, facts};
use loom::cli::{Cli, Command, ContractArgs};
use loom::contract_cmd;
use loom::gate_deps::NoStore;
use loom_gate::ports::GithubError;
use loom_gate::report::Report;
use loom_gate::testing::FakeGithub;

fn args(extra: &[&str]) -> Res<ContractArgs> {
    let mut argv = vec!["loom", "contract", "acme/pass", "1"];
    argv.extend_from_slice(extra);
    match Cli::try_parse_from(argv)?.command {
        Some(Command::Contract(parsed)) => Ok(parsed),
        other => Err(format!("not a contract: {other:?}").into()),
    }
}

// AC: TU-06.3
#[test]
fn contract_parses_its_flags() -> Res<()> {
    let a = args(&["--post", "--json"])?;
    assert!(a.post && a.json);
    assert_eq!(a.pr, 1);
    assert!(!args(&[])?.post);
    assert!(Cli::try_parse_from(["loom", "contract", "acme/pass"]).is_err());
    assert!(Cli::try_parse_from(["loom", "contract", "acme/pass", "x"]).is_err());
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn contract_cli_exit_1_on_failing_pr() -> Res<()> {
    let repo = Repo::pass()?;
    let pr = repo.with_claude_md_pr()?;
    let github = Arc::new(FakeGithub::default().with_pr(pr));
    let data = tempfile::tempdir()?;
    let d = deps(&repo, &github, data.path());
    let mut out = Vec::new();
    let code = contract_cmd::run(&args(&[])?, &d, &mut out).await?;
    let text = String::from_utf8(out)?;
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("R5") && text.contains("FAIL"), "{text}");
    assert!(
        github.posted().is_empty(),
        "without --post nothing is posted"
    );
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn contract_cli_post_posts_the_check_run() -> Res<()> {
    let repo = Repo::pass()?;
    let pr = repo.with_claude_md_pr()?;
    let head = pr.head_sha.clone();
    let github = Arc::new(FakeGithub::default().with_pr(pr));
    let data = tempfile::tempdir()?;
    let d = deps(&repo, &github, data.path());
    let mut out = Vec::new();
    let code = contract_cmd::run(&args(&["--post", "--json"])?, &d, &mut out).await?;
    assert_eq!(code, 1);
    let report: Report = serde_json::from_slice(&out)?;
    assert!(!report.passed());
    let posted = github.posted();
    assert_eq!(posted.len(), 1);
    assert_eq!(posted[0].1.head_sha, head);
    assert_eq!(posted[0].1.name, "loom-contract");
    assert!(!posted[0].1.success);
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn contract_cli_exit_2_when_the_pr_is_unknown() -> Res<()> {
    let repo = Repo::pass()?;
    let github = Arc::new(FakeGithub::with_facts(facts()?));
    let data = tempfile::tempdir()?;
    let d = deps(&repo, &github, data.path());
    let result = contract_cmd::run(&args(&[])?, &d, &mut Vec::new()).await;
    let message = format!("{:#}", result.err().ok_or("expected an error")?);
    assert!(
        message.contains("acme/pass") && message.contains("404"),
        "{message}"
    );
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn contract_cli_without_app_config_exits_2() -> Res<()> {
    let result = contract_cmd::execute(&args(&[])?, &|_| None, &mut Vec::new()).await;
    let message = format!("{:#}", result.err().ok_or("expected an error")?);
    assert!(
        message.contains("acme/pass") && message.contains("LOOM_GITHUB_APP_ID"),
        "{message}"
    );
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn contract_cli_with_a_plan_needs_no_state_store() -> Res<()> {
    // The contract's R4 reads the PR's story, not the merged stories.
    let repo = Repo::pass()?;
    let pr = repo.with_claude_md_pr()?;
    let github = Arc::new(FakeGithub::default().with_pr(pr));
    let data = tempfile::tempdir()?;
    let mut d = deps(&repo, &github, data.path());
    d.merged = Arc::new(NoStore);
    let plan = gate_fixture::planning_root();
    let plan = plan.to_string_lossy().into_owned();
    let argv = ["loom", "contract", "pass", "1", "--plan", plan.as_str()];
    let Some(Command::Contract(a)) = Cli::try_parse_from(argv)?.command else {
        return Err("not a contract".into());
    };
    let mut out = Vec::new();
    let code = contract_cmd::run(&a, &d, &mut out).await?;
    assert_eq!(code, 1, "{}", String::from_utf8_lossy(&out));
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn contract_cli_post_refused_names_the_pr_and_exits_2() -> Res<()> {
    let repo = Repo::pass()?;
    let pr = repo.with_claude_md_pr()?;
    let github = Arc::new(FakeGithub::default().with_pr(pr));
    let data = tempfile::tempdir()?;
    let mut d = deps(&repo, &github, data.path());
    d.poster = Arc::new(FakeGithub::default().failing(GithubError::Transport {
        message: "refused".into(),
    }));
    let mut out = Vec::new();
    let result = contract_cmd::run(&args(&["--post"])?, &d, &mut out).await;
    let message = format!("{:#}", result.err().ok_or("expected an error")?);
    assert!(
        message.contains("cannot post loom-contract on acme/pass #1")
            && message.contains("refused"),
        "{message}"
    );
    // The report was written before the post was tried.
    assert!(String::from_utf8(out)?.contains("R5"));
    Ok(())
}

// AC: TU-06.3
#[test]
fn the_binary_runs_contract_and_exits_2_without_the_app() -> Res<()> {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_loom"))
        .args(["contract", "acme/pass", "1"])
        .env_remove("LOOM_GITHUB_APP_ID")
        .env_remove("LOOM_GITHUB_APP_KEY_FILE")
        .output()?;
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains("pull request 1 of acme/pass") && err.contains("LOOM_GITHUB_APP_ID"),
        "{err}"
    );
    Ok(())
}
