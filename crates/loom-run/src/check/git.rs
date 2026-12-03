//! `git -C <dir> ...`, synchronously (T5), for the checks.

use std::path::Path;
use std::process::Command;

use super::CheckError;

/// What a git command printed and whether it succeeded.
pub(super) struct Out {
    /// True when git exited with status 0.
    pub ok: bool,
    /// Stdout as text.
    pub stdout: String,
}

/// Runs `git -C dir args`; an `Err` only when git cannot be started.
pub(super) fn run(dir: &Path, args: &[&str]) -> Result<Out, CheckError> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| CheckError::Git(format!("cannot start git: {e}")))?;
    Ok(Out {
        ok: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
    })
}

/// Like [`run`], but a non-zero exit is an error too.
pub(super) fn run_ok(dir: &Path, args: &[&str]) -> Result<String, CheckError> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| CheckError::Git(format!("cannot start git: {e}")))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(CheckError::Git(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}
