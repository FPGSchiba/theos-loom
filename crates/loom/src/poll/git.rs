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

/// Points `origin` at `remote` and fetches it; no file of the work tree changes.
pub(super) async fn fetch(auth: &GitAuth, clone: &Path, remote: &str) -> Result<(), AuthError> {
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
    Ok(())
}

/// Resets the work tree to the fetched `branch`: the clone is the poller's own, so nothing is lost.
pub(super) async fn reset(clone: &Path, branch: &str) -> Result<(), GitError> {
    let target = format!("refs/remotes/origin/{branch}");
    run(Some(clone), &pinned(&["reset", "--hard", &target])).await?;
    Ok(())
}

/// The commit the work tree is at.
pub(super) async fn head(clone: &Path) -> Result<String, GitError> {
    run(Some(clone), &pinned(&["rev-parse", "HEAD"])).await
}

/// Whether `commit` is in the history of `head`.
pub(super) async fn holds(clone: &Path, head: &str, commit: &str) -> bool {
    run(
        Some(clone),
        &pinned(&["merge-base", "--is-ancestor", commit, head]),
    )
    .await
    .is_ok()
}

/// The commits that the merge `merge` of a pull request with the head `head` left on the branch,
/// without `merge` itself.
///
/// A merge commit brings what only its other parents reach. A rebase makes a copy of each commit of
/// the pull request, which git knows by its patch (`--cherry-mark`), so the head is fetched when the
/// clone does not have it (its branch may be gone; GitHub serves a pull request's commits by their
/// sha). Without the head only the copies are missed, which costs an intake too many.
pub(super) async fn merged_commits(
    auth: &GitAuth,
    clone: &Path,
    merge: &str,
    head: &str,
) -> Result<Vec<String>, GitError> {
    let listed = |out: String| out.lines().map(str::to_owned).collect::<Vec<_>>();
    let parents = run(
        Some(clone),
        &pinned(&["rev-list", "--parents", "-n", "1", merge, "--"]),
    )
    .await?;
    let mut parents = parents.split_whitespace().skip(1);
    let (first, others) = (parents.next(), parents.count());
    if let Some(first) = first.filter(|_| others > 0) {
        let before = format!("^{first}");
        let own = run(
            Some(clone),
            &pinned(&["rev-list", "--reverse", merge, &before, "--"]),
        )
        .await?;
        return Ok(listed(own).into_iter().filter(|c| c != merge).collect());
    }
    let object = format!("{head}^{{commit}}");
    if run(Some(clone), &pinned(&["cat-file", "-e", &object]))
        .await
        .is_err()
    {
        let fetch = ["fetch", "--no-tags", "origin", head];
        if let Err(error) = auth
            .network(Some(clone), &pinned(&fetch), FETCH_LIMIT)
            .await
        {
            tracing::warn!(%error, head, "cannot fetch the head of a merged slicing");
            return Ok(Vec::new());
        }
    }
    let sides = format!("{head}...{merge}");
    let marked = run(
        Some(clone),
        &pinned(&[
            "rev-list",
            "--reverse",
            "--right-only",
            "--cherry-mark",
            &sides,
            "--",
        ]),
    )
    .await?;
    Ok(listed(marked)
        .iter()
        .filter_map(|line| line.strip_prefix('='))
        .filter(|c| *c != merge)
        .map(str::to_owned)
        .collect())
}

/// The commits of `from..head` that change the content of the epic in folder `scope` (R-q): its
/// own files and `tickets/tickets.toml` by any change, its stories by being added, removed or
/// renamed. A story file edited in place is the story's content, not the epic's.
pub(super) async fn content_changes(
    clone: &Path,
    from: &str,
    head: &str,
    scope: &str,
) -> Result<Vec<String>, GitError> {
    let range = format!("{from}..{head}");
    let commits = run(
        Some(clone),
        &pinned(&["log", "--format=%H", &range, "--", scope]),
    )
    .await?;
    let stories = format!("{scope}/tickets/");
    let breakdown = format!("{scope}/tickets/tickets.toml");
    let mut changing = Vec::new();
    for commit in commits.lines().filter(|c| !c.is_empty()) {
        let changes = run(
            Some(clone),
            &pinned(&[
                "diff-tree",
                "--no-commit-id",
                "--name-status",
                "-r",
                commit,
                "--",
                scope,
            ]),
        )
        .await?;
        let content = changes.lines().any(|line| {
            let mut fields = line.split('\t');
            let status = fields.next().unwrap_or_default();
            let path = fields.next().unwrap_or_default();
            let story_text = status == "M" && path.starts_with(&stories) && path != breakdown;
            !line.is_empty() && !story_text
        });
        if content {
            changing.push(commit.to_owned());
        }
    }
    Ok(changing)
}
