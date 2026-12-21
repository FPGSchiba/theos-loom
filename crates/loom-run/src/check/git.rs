//! `git -C <dir> ...`, synchronously (T5), for the checks. The directory is a worker's clone, so
//! every call goes through [`crate::clone_git`]: nothing of the clone's configuration runs.

use std::ffi::OsStr;
use std::path::Path;

use super::CheckError;
use crate::git::GitError;

/// What a git command printed and whether it succeeded.
pub(super) struct Out {
    /// True when git exited with status 0.
    pub ok: bool,
    /// Stdout as text.
    pub stdout: String,
}

fn os<'a>(args: &'a [&'a str]) -> Vec<&'a OsStr> {
    args.iter().map(OsStr::new).collect()
}

fn failed(args: &[&str], error: &GitError) -> CheckError {
    match error {
        GitError::Failed { stderr, .. } => {
            CheckError::Git(format!("git {}: {stderr}", args.join(" ")))
        }
        other => CheckError::Git(other.to_string()),
    }
}

/// Runs `git -C dir args`; an `Err` only when git cannot be started or the clone is refused.
pub(super) fn run(dir: &Path, args: &[&str]) -> Result<Out, CheckError> {
    let out = crate::clone_git::run(dir, &os(args)).map_err(|e| failed(args, &e))?;
    Ok(Out {
        ok: out.ok,
        stdout: out.stdout,
    })
}

/// Like [`run`], but a non-zero exit is an error too.
pub(super) fn run_ok(dir: &Path, args: &[&str]) -> Result<String, CheckError> {
    crate::clone_git::run_ok(dir, None, &os(args)).map_err(|e| failed(args, &e))
}
