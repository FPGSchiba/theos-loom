//! Git for the crash test, with `anyhow` errors; raw bytes where a file is compared byte for byte.

use std::path::Path;
use std::process::Command;

use anyhow::{anyhow, bail};

/// Runs `git <args>` in `cwd` and returns its stdout untouched.
pub fn bytes(cwd: &Path, args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let out = Command::new("git").current_dir(cwd).args(args).output()?;
    if !out.status.success() {
        bail!(
            "git {args:?} in {} failed: {}",
            cwd.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(out.stdout)
}

/// Runs `git <args>` in `cwd` and returns trimmed stdout (the shared helper of `common`).
pub fn text(cwd: &Path, args: &[&str]) -> anyhow::Result<String> {
    crate::common::git(cwd, args).map_err(|e| anyhow!("{e}"))
}
