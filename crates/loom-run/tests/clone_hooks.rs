//! The `commit-msg` hook Loom writes into a run's clone (spec R-m).

use std::path::Path;
use std::process::Command;

use loom_core::run::RunId;
use loom_run::clone_hooks::install_commit_msg;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into())
    }
}

fn clone() -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    git(dir.path(), &["init", "-q"])?;
    for (key, value) in [
        ("user.email", "t@example.com"),
        ("user.name", "T"),
        ("commit.gpgsign", "false"),
    ] {
        git(dir.path(), &["config", key, value])?;
    }
    Ok(dir)
}

fn commit(dir: &Path, message: &str) -> TestResult {
    git(dir, &["commit", "-q", "--allow-empty", "-m", message])?;
    Ok(())
}

fn message(dir: &Path, rev: &str) -> Result<String, Box<dyn std::error::Error>> {
    git(dir, &["log", "-1", "--format=%B", rev])
}

// AC: TU-05.2
#[test]
fn a_commit_gets_both_trailers_once() -> TestResult {
    let dir = clone()?;
    let run = RunId::new();
    install_commit_msg(dir.path(), "ED-12", run)?;
    commit(dir.path(), "feat: x")?;
    let text = message(dir.path(), "HEAD")?;
    let trailers = format!("Loom-Story: ED-12\nLoom-Run: {run}");
    assert!(text.starts_with("feat: x\n"), "{text}");
    assert!(text.contains(&trailers), "{text}");
    assert_eq!(text.matches("Loom-Story:").count(), 1, "{text}");
    assert_eq!(text.matches("Loom-Run:").count(), 1, "{text}");
    Ok(())
}

// AC: TU-05.2
#[test]
fn trailers_already_present_are_not_added_twice() -> TestResult {
    let dir = clone()?;
    let run = RunId::new();
    install_commit_msg(dir.path(), "ED-12", run)?;
    let message_with = format!("feat: y\n\nLoom-Story: ED-12\nLoom-Run: {run}\n");
    commit(dir.path(), &message_with)?;
    let text = message(dir.path(), "HEAD")?;
    assert_eq!(text.matches("Loom-Story:").count(), 1, "{text}");
    assert_eq!(text.matches("Loom-Run:").count(), 1, "{text}");
    // A second commit gets its own, once.
    commit(dir.path(), "fix: z")?;
    let text = message(dir.path(), "HEAD")?;
    assert_eq!(text.matches("Loom-Story:").count(), 1, "{text}");
    Ok(())
}

// AC: TU-05.2
#[test]
fn the_hook_goes_where_git_looks_in_a_linked_worktree() -> TestResult {
    let dir = clone()?;
    commit(dir.path(), "init")?;
    let linked = tempfile::tempdir()?;
    let work = linked.path().join("wt");
    git(
        dir.path(),
        &["worktree", "add", "-q", "-b", "b", &work.to_string_lossy()],
    )?;
    let run = RunId::new();
    install_commit_msg(&work, "ED-13", run)?;
    commit(&work, "feat: w")?;
    assert!(message(&work, "HEAD")?.contains("Loom-Story: ED-13"));
    Ok(())
}

// AC: TU-05.2
#[test]
fn a_key_with_a_quote_cannot_break_out_of_the_script() -> TestResult {
    let dir = clone()?;
    install_commit_msg(dir.path(), "a'b; touch pwned", RunId::new())?;
    commit(dir.path(), "feat: q")?;
    assert!(message(dir.path(), "HEAD")?.contains("Loom-Story: a'b; touch pwned"));
    assert!(!dir.path().join("pwned").exists());
    Ok(())
}
