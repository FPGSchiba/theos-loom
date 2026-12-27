//! TU-06.3, live: the Loom GitHub App posts `loom-contract` on a real pull request and reads a
//! real repository's protection (spec §5.10, R-u).
//!
//! Ignored by default: it needs the App, its key and a sandbox repository, which only Jann has.
//! He runs it with `cargo nextest run -p loom-gate --run-ignored only app_live`, after the setup
//! in `crates/loom-gate/README.md`. It reads:
//!
//! - `LOOM_GITHUB_APP_ID` and `LOOM_GITHUB_APP_KEY_FILE`: the App (as Loom itself does);
//! - `LOOM_LIVE_SANDBOX_REPO`: the sandbox, `owner/name`;
//! - `LOOM_LIVE_SANDBOX_PR`: the number of an open pull request in it.

use loom_gate::contract::{CHECK_NAME, build_input, evaluate, post};
use loom_gate::github::{AppClient, AppConfig};
use loom_gate::ports::GithubReader;
use loom_gate::repo::{Checkout, RepoId};
use loom_gate::testing::{FakeApprovals, FakeRuns};

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// The sandbox repository and pull request the environment names.
fn sandbox() -> Result<(RepoId, u64), Box<dyn std::error::Error>> {
    let repo = std::env::var("LOOM_LIVE_SANDBOX_REPO")
        .map_err(|_| "set LOOM_LIVE_SANDBOX_REPO to the sandbox's owner/name")?
        .parse::<RepoId>()?;
    let pr = std::env::var("LOOM_LIVE_SANDBOX_PR")
        .map_err(|_| "set LOOM_LIVE_SANDBOX_PR to the number of the sandbox's pull request")?
        .trim()
        .parse::<u64>()?;
    Ok((repo, pr))
}

// AC: TU-06.3
#[tokio::test]
#[ignore = "needs the Loom GitHub App, its key and a sandbox repo; run by hand (decision 0033)"]
async fn posts_loom_contract_on_the_sandbox_pr() -> TestResult {
    let config = AppConfig::from_env()?;
    let client = AppClient::new(&config)?;
    let (repo, pr) = sandbox()?;

    let data = tempfile::tempdir()?;
    let url = format!("https://github.com/{}/{}.git", repo.owner, repo.name);
    let checkout = Checkout::open_or_clone(
        data.path(),
        "sandbox",
        &url,
        &loom_run::git_auth::GitAuth::ambient(),
    )
    .await?;
    let runs = FakeRuns::none();
    let approvals = FakeApprovals::none();
    let input = build_input(&checkout, &client, &runs, &approvals, None, &repo, pr).await?;
    let report = evaluate(&input);
    post(&client, &repo, &report, &input.pr.head_sha).await?;

    let facts = client
        .repo_facts(&repo, &input.pr.base_ref, &input.pr.head_sha)
        .await?;
    let ours: Vec<_> = facts
        .check_runs
        .iter()
        .filter(|run| run.name == CHECK_NAME)
        .collect();
    assert!(
        !ours.is_empty(),
        "no `{CHECK_NAME}` check run on {}: {:?}",
        input.pr.head_sha,
        facts.check_runs
    );
    let latest = ours.last().ok_or("no run")?;
    assert_eq!(
        latest.app_id,
        Some(client.app_id()),
        "the latest `{CHECK_NAME}` was not posted by the Loom App: {latest:?}"
    );
    assert_eq!(latest.status, "completed");
    let expected = if report.passed() {
        "success"
    } else {
        "failure"
    };
    assert_eq!(latest.conclusion.as_deref(), Some(expected));
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
#[ignore = "needs the Loom GitHub App, its key and a sandbox repo; run by hand (decision 0033)"]
async fn reads_sandbox_protection() -> TestResult {
    let config = AppConfig::from_env()?;
    let client = AppClient::new(&config)?;
    let (repo, pr) = sandbox()?;
    let facts = client.pull_request(&repo, pr).await?;
    // The settings, the rules in force (rulesets), classic protection and the check runs, all
    // through the App; any refusal (a missing permission) is an error here.
    let github = client
        .repo_facts(&repo, &facts.base_ref, &facts.base_sha)
        .await?;
    // GitHub never allows all three merge methods to be off.
    let settings = &github.settings;
    assert!(
        settings.allow_squash_merge || settings.allow_merge_commit || settings.allow_rebase_merge,
        "{settings:?}"
    );
    // The sandbox has one ruleset on its default branch (README, step 4), so the App read it.
    let protection = &github.protection;
    assert!(
        protection.exists,
        "the sandbox's default branch has no ruleset: add the one of the README's step 4 ({protection:?})"
    );
    // What GitHub shows the App of the ruleset's bypass actors: this assertion is how we learn
    // whether the App's permissions let audit R3 see them at all.
    assert!(
        protection.bypass_unknown.is_empty(),
        "GitHub hides the bypass actors of the rulesets {:?} from the App, so audit R3 fails on \
         every repository with a ruleset; report this (the App's Administration permission \
         decides it)",
        protection.bypass_unknown
    );
    Ok(())
}
