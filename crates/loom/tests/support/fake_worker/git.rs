//! `git` in the run's clone, with an identity of its own.

use std::path::Path;
use std::process::Command;

/// Runs `git <args>` in `cwd` and returns its trimmed stdout.
pub fn run(cwd: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .current_dir(cwd)
        .args([
            "-c",
            "user.name=Fake Claude",
            "-c",
            "user.email=fake@example.test",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .map_err(|e| format!("git {args:?}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Stages `paths` and commits them with `message`; the clone's `commit-msg` hook adds the trailers.
pub fn commit(cwd: &Path, paths: &[&str], message: &str) -> Result<(), String> {
    let mut add = vec!["add", "--"];
    add.extend(paths);
    run(cwd, &add)?;
    run(cwd, &["commit", "-q", "-m", message]).map(drop)
}

/// Rewrites the last commit of `work` with another message.
pub fn amend(work: &Path, message: &str) -> Result<(), String> {
    run(work, &["commit", "-q", "--amend", "-m", message]).map(drop)
}

/// What a person does meanwhile, from a clone of their own (so without the run's hook): a commit on
/// the branch of `work` on its remote, and a push of it.
pub fn person_pushes(work: &Path) -> Result<(), String> {
    let branch = run(work, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    let url = run(work, &["remote", "get-url", "origin"])?;
    let theirs = tempfile::tempdir().map_err(|e| e.to_string())?;
    let at = theirs.path();
    run(at, &["clone", "-q", "--branch", &branch, &url, "."])?;
    std::fs::write(at.join("note.txt"), "a note").map_err(|e| e.to_string())?;
    commit(at, &["note.txt"], "docs: a person's note")?;
    run(at, &["push", "-q", "origin", "HEAD"]).map(drop)
}
