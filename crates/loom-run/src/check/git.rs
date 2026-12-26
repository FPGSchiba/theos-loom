//! `git` in a clone, synchronously (T5), for the checks. They run inside the worker's container
//! (`CloneView`), where git on `/work` is the worker's own business, so this is plain
//! [`crate::git::run_blocking`] (spec §10.6, §10.7).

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

/// Runs `git args` in `dir`; an `Err` only when git cannot be started or the guard refuses it.
pub(super) fn run(dir: &Path, args: &[&str]) -> Result<Out, CheckError> {
    let out = crate::git::run_blocking(Some(dir), &os(args)).map_err(|e| failed(args, &e))?;
    Ok(Out {
        ok: out.ok,
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
    })
}

/// Like [`run`], but a non-zero exit is an error too.
pub(super) fn run_ok(dir: &Path, args: &[&str]) -> Result<String, CheckError> {
    bytes_ok(dir, args).map(|out| String::from_utf8_lossy(&out).into_owned())
}

/// Like [`run_ok`], but stdout as the bytes git wrote, for a blob that is not text.
pub(super) fn bytes_ok(dir: &Path, args: &[&str]) -> Result<Vec<u8>, CheckError> {
    let out = crate::git::run_blocking(Some(dir), &os(args)).map_err(|e| failed(args, &e))?;
    if out.ok {
        Ok(out.stdout)
    } else {
        Err(CheckError::Git(format!(
            "git {}: {}",
            args.join(" "),
            out.stderr
        )))
    }
}
