//! Helpers shared by the state sync's test binaries.
//!
//! This file holds only what every binary that declares `mod common;` uses: `git`, `TestError`,
//! `BRANCH`, `posix`. The rest is in `world.rs`, `world_ops.rs` and `hooks.rs`, which a binary includes with
//! `#[path = "common/world.rs"] mod world;` only when it uses all of it. That keeps clippy's
//! `dead_code` quiet in every binary without `#[allow]` (forbidden) or an `#[expect]` that would
//! be unfulfilled in a binary that does use the item. A binary needing a part of a file splits
//! that file further instead of silencing the lint.

use std::path::Path;
use std::process::Command;

/// The error type of the helpers and the tests.
pub type TestError = Box<dyn std::error::Error>;

/// The branch of the planning repo.
pub const BRANCH: &str = "main";

/// Runs `git <args>` in `cwd` and returns trimmed stdout.
pub fn git(cwd: &Path, args: &[&str]) -> Result<String, TestError> {
    let out = Command::new("git").current_dir(cwd).args(args).output()?;
    if !out.status.success() {
        return Err(format!(
            "git {args:?} in {} failed: {}",
            cwd.display(),
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// `path` with `/` separators, for a shell script.
pub fn posix(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
