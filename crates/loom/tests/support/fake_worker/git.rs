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
