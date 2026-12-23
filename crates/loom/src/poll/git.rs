//! The poller's git commands, all through the git CLI (T5) by `loom_run::git`.

use std::ffi::OsStr;
use std::path::Path;

use loom_run::git::{FETCH_LIMIT, GitError, run};

use crate::git_auth::{AuthError, GitAuth};
use crate::whole_clone::{self, CloneSpec};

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

/// Makes `clone` a whole clone of `remote`'s `branch` unless it is one (`whole_clone`); returns
/// whether it cloned.
pub(super) async fn ensure_clone<E>(
    auth: &GitAuth,
    remote: &str,
    branch: &str,
    clone: &Path,
) -> Result<bool, E>
where
    E: From<std::io::Error> + From<AuthError> + From<GitError>,
{
    let spec = CloneSpec {
        remote,
        branch,
        clone,
        options: &PINNED,
        config: &[],
    };
    whole_clone::ensure(auth, &spec).await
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
