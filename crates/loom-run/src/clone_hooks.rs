//! The git hooks Loom writes into a run's clone (spec R-m).
//!
//! `commit-msg` appends the trailers `Loom-Story` and `Loom-Run` to every commit message with
//! `git interpret-trailers`, so the rule that every commit names its story and run (P06 R8) is
//! enforced in code, not asked of the model.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use loom_core::run::RunId;

/// Writes `commit-msg` into the hooks directory git uses for the clone or work tree `work`.
///
/// # Errors
///
/// When git cannot name the hooks directory or the hook cannot be written.
pub fn install_commit_msg(work: &Path, story: &str, run: RunId) -> io::Result<()> {
    let dir = hooks_dir(work)?;
    fs::create_dir_all(&dir)?;
    let path = dir.join("commit-msg");
    fs::write(&path, script(story, run))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// The hooks directory of `work` (`git rev-parse --git-path hooks`): the shared one for a linked
/// worktree, and `core.hooksPath` when it is set.
fn hooks_dir(work: &Path) -> io::Result<PathBuf> {
    let out = Command::new("git")
        .arg("-C")
        .arg(work)
        .args(["rev-parse", "--git-path", "hooks"])
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "git rev-parse --git-path hooks in {}: {}",
            work.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(work.join(String::from_utf8_lossy(&out.stdout).trim()))
}

/// The hook script; every value is single-quoted so a key cannot break out of it.
fn script(story: &str, run: RunId) -> String {
    format!(
        "#!/bin/sh\n\
         # Written by Loom: every commit of this run names its story and its run.\n\
         exec git interpret-trailers --in-place --if-exists addIfDifferent \
         --trailer {} --trailer {} \"$1\"\n",
        quote(&format!("Loom-Story: {story}")),
        quote(&format!("Loom-Run: {run}")),
    )
}

/// `text` as one POSIX shell word.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}
