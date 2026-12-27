//! `loom::github::Gh` against the fake `gh` (`tests/support/fake_gh.rs`; its file formats are
//! documented there). No AC of its own.
#![cfg(test)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use loom::github::{Gh, GithubError};
use loom::verdict::BranchPrs;
use serde_json::{Value, json};

const TOKEN: &str = "ghp_secret-value-123";
const VAR: &str = "LOOM_TEST_GH_TOKEN_B10";

fn fake_gh() -> PathBuf {
    let exe = std::env::current_exe().expect("the test binary's path");
    let profile = exe
        .parent()
        .and_then(Path::parent)
        .expect("the test binary lives in <target>/<profile>/deps");
    let path = profile
        .join("examples")
        .join(format!("fake_gh{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.is_file(),
        "the fake gh is not built at {}; build it with `cargo build -p loom --example fake_gh`",
        path.display()
    );
    path
}

fn same_dir(a: &str, b: &Path) -> bool {
    std::fs::canonicalize(a).expect("a") == std::fs::canonicalize(b).expect("b")
}

struct Setup {
    dir: tempfile::TempDir,
    gh: Gh,
}

/// `gh`'s own folder under the setup's directory.
fn home_of(dir: &Path) -> PathBuf {
    dir.join("gh-home")
}

impl Setup {
    /// A `Gh` whose token variable holds `TOKEN`, with the fake's files in `dir`.
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let log = dir.path().join("calls.jsonl");
        let state = dir.path().join("state.json");
        let gh = Gh::new(VAR)
            .with_program(fake_gh())
            .with_home(home_of(dir.path()))
            .with_env_source(|name| (name == VAR).then(|| TOKEN.to_owned()))
            .with_env("FAKE_GH_LOG", log.display().to_string())
            .with_env("FAKE_GH_STATE", state.display().to_string());
        Self { dir, gh }
    }

    fn with_env(mut self, name: &str, value: &str) -> Self {
        self.gh = self.gh.with_env(name, value);
        self
    }

    fn state(&self, value: &Value) {
        std::fs::write(self.dir.path().join("state.json"), value.to_string()).expect("state");
    }

    fn calls(&self) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str(l).expect("a JSON line"))
            .collect()
    }

    /// What the last call got on its stdin.
    fn last_stdin(&self) -> String {
        let calls = self.calls();
        let last = calls.last().expect("a recorded call");
        last["stdin"].as_str().expect("stdin").to_owned()
    }

    fn last_argv(&self) -> Vec<String> {
        let calls = self.calls();
        let last = calls.last().expect("a recorded call");
        serde_json::from_value(last["argv"].clone()).expect("argv")
    }
}

fn pr_json(number: u64, state: &str) -> Value {
    json!({"number": number, "state": state, "title": "t", "body": "b",
           "headRefName": "loom/x", "headRefOid": "abc123", "baseRefName": "main"})
}

#[tokio::test]
async fn create_returns_the_number() {
    let s = Setup::new().with_env("FAKE_GH_CREATE_NUMBER", "17");
    let n =
        s.gh.create("o/r", "main", "loom/slice-E1", "feat: slice", "body")
            .await
            .expect("create");
    assert_eq!(n, 17);
    assert_eq!(
        s.last_argv(),
        [
            "pr",
            "create",
            "--repo",
            "o/r",
            "--base",
            "main",
            "--head",
            "loom/slice-E1",
            "--title",
            "feat: slice",
            "--body-file",
            "-"
        ]
    );
    assert_eq!(s.last_stdin(), "body");
    let cwd = s.calls()[0]["cwd"].as_str().expect("cwd").to_owned();
    assert!(same_dir(&cwd, &home_of(s.dir.path())));
}

/// Decision 0058, umbrella §3.2: `gh` names its repository and its pull request, runs in Loom's
/// own folder (never a clone) and gets nothing of Loom's environment but `PATH`, that folder and
/// the token.
#[tokio::test]
async fn every_call_names_its_repo_runs_in_looms_folder_and_gets_a_cleared_environment() {
    let s = Setup::new();
    s.state(&json!({"7": pr_json(7, "OPEN"), "loom/x": pr_json(7, "OPEN")}));
    s.gh.create("o/r", "main", "loom/x", "t", "b")
        .await
        .expect("create");
    s.gh.view("o/r", 7).await.expect("view");
    s.gh.find("o/r", "loom/x").await.expect("find");
    s.gh.merge_commit("o/r", 7).await.expect("merge commit");
    s.gh.edit_body("o/r", 7, "b").await.expect("edit");
    s.gh.close("o/r", 7, "c").await.expect("close");
    s.gh.merge_squash("o/r", 7, "abc123").await.expect("merge");
    let home = home_of(s.dir.path());
    let calls = s.calls();
    // Closing says why first, in a call of its own.
    assert_eq!(calls.len(), 8);
    for call in calls {
        let argv: Vec<String> = serde_json::from_value(call["argv"].clone()).expect("argv");
        if argv[0] == "api" {
            assert_eq!(argv[3], "repos/o/r/pulls/7", "{argv:?}");
        } else {
            let repo = argv.iter().position(|a| a == "--repo").expect("--repo");
            assert_eq!(argv[repo + 1], "o/r", "{argv:?}");
        }
        if argv[1] == "create" {
            assert!(argv.contains(&"--head".to_owned()), "{argv:?}");
        } else {
            // The pull request by number or branch, never "the one of the checked-out branch".
            assert!(!argv[2].starts_with('-'), "{argv:?}");
        }
        assert!(same_dir(call["cwd"].as_str().expect("cwd"), &home));
        assert!(same_dir(call["home"].as_str().expect("HOME"), &home));
        let config = call["gh_config_dir"].as_str().expect("GH_CONFIG_DIR");
        assert!(
            Path::new(config).starts_with(home.to_str().expect("utf-8")),
            "{config}"
        );
        let keys: Vec<String> = serde_json::from_value(call["env_keys"].clone()).expect("keys");
        for key in &keys {
            let allowed = ["PATH", "HOME", "GH_CONFIG_DIR", "GH_TOKEN", "SYSTEMROOT"]
                .contains(&key.as_str())
                || key.starts_with("FAKE_");
            assert!(allowed, "{key} reached gh: {keys:?}");
        }
        assert_eq!(call["gh_token"], TOKEN);
    }
}

#[tokio::test]
async fn view_parses_the_facts() {
    let s = Setup::new();
    s.state(&json!({"7": pr_json(7, "MERGED")}));
    let facts = s.gh.view("o/r", 7).await.expect("view");
    assert_eq!(facts.number, 7);
    assert_eq!(facts.state, "MERGED");
    assert_eq!(facts.head, "abc123");
    assert_eq!(facts.title, "t");
    assert_eq!(facts.body, "b");
    let argv = s.last_argv();
    assert_eq!(&argv[..5], ["pr", "view", "7", "--repo", "o/r"]);
    assert_eq!(argv[5], "--json");
}

#[tokio::test]
async fn edit_close_and_merge_issue_the_expected_commands() {
    let s = Setup::new();
    s.gh.edit_body("o/r", 7, "new body").await.expect("edit");
    assert_eq!(
        s.last_argv(),
        [
            "api",
            "--method",
            "PATCH",
            "repos/o/r/pulls/7",
            "--silent",
            "--input",
            "-"
        ]
    );
    let sent = s.last_stdin();
    assert_eq!(
        serde_json::from_str::<Value>(&sent).expect("JSON"),
        json!({"body": "new body"})
    );
    s.gh.close("o/r", 7, "run R1 failed").await.expect("close");
    let calls = s.calls();
    assert_eq!(
        calls[1]["argv"],
        json!(["pr", "comment", "7", "--repo", "o/r", "--body-file", "-"])
    );
    assert_eq!(calls[1]["stdin"], "run R1 failed");
    assert_eq!(s.last_argv(), ["pr", "close", "7", "--repo", "o/r"]);
    s.gh.merge_squash("o/r", 7, "abc123").await.expect("merge");
    assert_eq!(
        s.last_argv(),
        [
            "pr",
            "merge",
            "7",
            "--repo",
            "o/r",
            "--squash",
            "--match-head-commit",
            "abc123"
        ]
    );
}

#[tokio::test]
async fn the_token_is_passed_as_gh_token_and_never_recorded_in_arguments() {
    let s = Setup::new();
    s.state(&json!({"7": pr_json(7, "OPEN")}));
    s.gh.view("o/r", 7).await.expect("view");
    s.gh.edit_body("o/r", 7, "b").await.expect("edit");
    for call in s.calls() {
        assert_eq!(call["gh_token"], TOKEN);
        let argv = call["argv"].to_string();
        assert!(!argv.contains(TOKEN), "token in argv: {argv}");
        assert!(!argv.contains(VAR), "variable name in argv: {argv}");
    }
    assert!(!format!("{:?}", s.gh).contains(TOKEN));
}

#[tokio::test]
async fn the_token_is_read_from_the_named_process_variable() {
    // `PATH` is set in every test process; no test may set a variable (`unsafe`).
    let dir = tempfile::tempdir().expect("dir");
    let log = dir.path().join("calls.jsonl");
    let gh = Gh::new("PATH")
        .with_program(fake_gh())
        .with_env("FAKE_GH_LOG", log.display().to_string());
    gh.merge_squash("o/r", 1, "abc123").await.expect("merge");
    let line = std::fs::read_to_string(&log).expect("log");
    let call: Value = serde_json::from_str(line.lines().next().expect("a call")).expect("json");
    assert_eq!(call["gh_token"], std::env::var("PATH").expect("PATH"));
}

#[tokio::test]
async fn a_missing_token_variable_is_its_own_error() {
    let gh = Gh::new("LOOM_TEST_GH_TOKEN_B10_UNSET").with_program(fake_gh());
    let err = gh
        .merge_squash("o/r", 1, "abc123")
        .await
        .expect_err("no token");
    assert!(
        matches!(&err, GithubError::MissingToken { var } if var == "LOOM_TEST_GH_TOKEN_B10_UNSET"),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_failing_gh_is_a_typed_error_naming_the_command_without_the_token() {
    let s = Setup::new().with_env("FAKE_GH_FAIL", "1");
    let err =
        s.gh.merge_squash("o/r", 7, "abc123")
            .await
            .expect_err("fails");
    match &err {
        GithubError::Failed {
            command, stderr, ..
        } => {
            assert_eq!(command, "gh pr merge");
            assert!(stderr.contains("fake gh failure"), "{stderr}");
        }
        other => panic!("wrong error: {other:?}"),
    }
    for text in [err.to_string(), format!("{err:?}")] {
        assert!(!text.contains(TOKEN), "token leaked: {text}");
        assert!(text.contains("gh pr merge"), "{text}");
    }
}

#[tokio::test]
async fn the_verdict_client_finds_the_pr_of_the_runs_branch_by_name_not_in_the_clone() {
    let s = Setup::new();
    assert!(
        s.gh.of_branch("o/r", "loom/x")
            .await
            .expect("none")
            .is_none()
    );
    // What the clone's branch would give is never asked for.
    s.state(&json!({"current": pr_json(8, "OPEN"), "loom/x": pr_json(9, "OPEN")}));
    let facts =
        s.gh.of_branch("o/r", "loom/x")
            .await
            .expect("pr")
            .expect("a pr");
    assert_eq!(facts.number, 9);
    let call = s.calls().pop().expect("call");
    assert_eq!(call["gh_token"], TOKEN);
    let argv: Vec<String> = serde_json::from_value(call["argv"].clone()).expect("argv");
    assert_eq!(&argv[..5], ["pr", "view", "loom/x", "--repo", "o/r"]);
    assert!(same_dir(
        call["cwd"].as_str().expect("cwd"),
        &home_of(s.dir.path())
    ));
}

#[tokio::test]
async fn a_create_without_a_pull_request_number_is_unreadable() {
    let s = Setup::new().with_env("FAKE_GH_CREATE_NUMBER", "not-a-number");
    let err =
        s.gh.create("o/r", "main", "loom/x", "t", "b")
            .await
            .expect_err("no number");
    assert!(
        matches!(&err, GithubError::Unreadable { command, .. } if command == "gh pr create"),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_view_of_something_that_is_no_pull_request_is_unreadable() {
    let s = Setup::new();
    s.state(&json!({"7": {"number": "seven"}}));
    let err = s.gh.view("o/r", 7).await.expect_err("not a pr");
    assert!(
        matches!(&err, GithubError::Unreadable { command, .. } if command == "gh pr view"),
        "{err:?}"
    );
}

#[tokio::test]
async fn a_gh_that_cannot_be_started_is_a_spawn_error() {
    let s = Setup::new();
    let gh = s.gh.clone().with_program(s.dir.path().join("no-such-gh"));
    let err = gh
        .merge_squash("o/r", 1, "abc123")
        .await
        .expect_err("no program");
    assert!(
        matches!(&err, GithubError::Spawn { command, .. } if command == "gh pr merge"),
        "{err:?}"
    );
}

#[tokio::test]
async fn the_verdict_client_reports_a_failing_gh_as_an_error() {
    let s = Setup::new().with_env("FAKE_GH_FAIL", "1");
    let err = s.gh.of_branch("o/r", "loom/x").await.expect_err("gh fails");
    assert!(err.to_string().contains("gh pr view"), "{err}");
}

// Linux takes at most 128 KiB in one argument, and GitHub 65,536 characters in a body, which are
// more bytes than that: a text never travels as an argument.
#[tokio::test]
async fn a_body_or_comment_longer_than_an_argument_may_be_arrives_whole() {
    let s = Setup::new();
    let long = "\u{1f9f5}".repeat(60_000);
    assert!(long.len() > 128 * 1024);
    s.gh.create("o/r", "main", "loom/x", "t", &long)
        .await
        .expect("create");
    assert_eq!(s.last_stdin(), long);
    s.gh.edit_body("o/r", 7, &long).await.expect("edit");
    let sent: Value = serde_json::from_str(&s.last_stdin()).expect("JSON");
    assert_eq!(sent["body"], long);
    s.gh.close("o/r", 7, &long).await.expect("close");
    assert_eq!(s.calls()[2]["stdin"], long);
}

// A GitHub that never answers must not hold a step, and with it its item, for ever.
#[tokio::test]
async fn a_gh_that_does_not_end_is_killed_and_is_a_timeout() {
    let s = Setup::new().with_env("FAKE_GH_HANG", "1");
    let gh = s.gh.clone().with_limit(Duration::from_millis(300));
    let started = std::time::Instant::now();
    let err = tokio::time::timeout(Duration::from_secs(60), gh.view("o/r", 7))
        .await
        .expect("the call ends by its own limit")
        .expect_err("no answer");
    assert!(started.elapsed() < Duration::from_secs(30));
    assert!(
        matches!(&err, GithubError::TimedOut { command, .. } if command == "gh pr view"),
        "{err:?}"
    );
}
