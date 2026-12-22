//! The poller's git commands, all through the git CLI (T5) by `loom_run::git`.

use std::ffi::OsStr;
use std::path::Path;

use loom_run::git::{CLONE_LIMIT, FETCH_LIMIT, GitError, run};

use crate::git_auth::{AuthError, GitAuth};

/// Config every command of the poller runs with: the user's line-ending setting never changes the
/// bytes that are hashed, and no maintenance outlives a call.
const PINNED: [&str; 8] = [
    "-c",
    "core.autocrlf=false",
    "-c",
    "core.safecrlf=false",
    "-c",
    "gc.autoDetach=false",
    "-c",
    "maintenance.autoDetach=false",
];

fn pinned<'a>(args: &'a [&'a str]) -> Vec<&'a OsStr> {
    PINNED.iter().chain(args).map(OsStr::new).collect()
}

/// Whether `clone` is a git work tree already.
pub(super) fn is_clone(clone: &Path) -> bool {
    clone.join(".git").exists()
}

/// `git clone --branch <branch> <remote> <clone>`.
pub(super) async fn clone_remote(
    auth: &GitAuth,
    remote: &str,
    branch: &str,
    clone: &Path,
) -> Result<(), AuthError> {
    let words = ["clone", "--branch", branch, "--", remote];
    let mut args = pinned(&words);
    args.push(clone.as_os_str());
    auth.network(None, &args, CLONE_LIMIT).await?;
    Ok(())
}

/// Points `origin` at `remote`, fetches it, and resets the work tree to `origin/<branch>`: the
/// clone is the poller's own, so nothing is lost.
pub(super) async fn fetch_and_reset(
    auth: &GitAuth,
    clone: &Path,
    remote: &str,
    branch: &str,
) -> Result<(), AuthError> {
    run(
        Some(clone),
        &pinned(&["remote", "set-url", "origin", remote]),
    )
    .await?;
    auth.network(
        Some(clone),
        &pinned(&["fetch", "--prune", "origin"]),
        FETCH_LIMIT,
    )
    .await?;
    let target = format!("origin/{branch}");
    run(Some(clone), &pinned(&["reset", "--hard", &target])).await?;
    Ok(())
}

/// The commit the work tree is at.
pub(super) async fn head(clone: &Path) -> Result<String, GitError> {
    run(Some(clone), &pinned(&["rev-parse", "HEAD"])).await
}

/// The latest commit that touched `path` (a file or folder), `None` when none did.
pub(super) async fn last_commit(clone: &Path, path: &str) -> Result<Option<String>, GitError> {
    let out = run(
        Some(clone),
        &pinned(&["log", "-1", "--format=%H", "HEAD", "--", path]),
    )
    .await?;
    Ok(Some(out).filter(|c| !c.is_empty()))
}
