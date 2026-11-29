//! The git commands of one flush, all through the git CLI (T5) by `loom_run::git`.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use loom_run::git::{FETCH_LIMIT, GitError, run_network, run_str};

use super::SyncError;

/// The directory Loom owns in the planning repo.
pub(super) const STATE_DIR: &str = "_state";

/// `git fetch <remote>`.
pub(super) async fn fetch(clone: &Path, remote: &str) -> Result<(), GitError> {
    run_network(
        Some(clone),
        &["fetch".as_ref(), remote.as_ref()],
        FETCH_LIMIT,
    )
    .await?;
    Ok(())
}

/// `git reset --hard <remote>/<branch>`: the clone is Loom's own, so nothing is lost.
pub(super) async fn reset_hard(clone: &Path, remote: &str, branch: &str) -> Result<(), GitError> {
    let target = format!("{remote}/{branch}");
    run_str(Some(clone), &["reset", "--hard", &target]).await?;
    Ok(())
}

/// Stages every change under `_state/`, additions, edits and deletions.
pub(super) async fn stage_state(clone: &Path) -> Result<(), GitError> {
    run_str(Some(clone), &["add", "-A", "--", STATE_DIR]).await?;
    Ok(())
}

/// The staged paths, relative to the clone.
pub(super) async fn staged_paths(clone: &Path) -> Result<Vec<String>, GitError> {
    let out = run_str(Some(clone), &["diff", "--cached", "--name-only"]).await?;
    Ok(out.lines().map(str::to_owned).collect())
}

/// Refuses paths outside `_state/`: the sync never commits them.
///
/// # Errors
/// [`SyncError::OutsideState`] listing the paths outside the state directory.
pub(super) fn check_only_state(paths: &[String]) -> Result<(), SyncError> {
    let prefix = format!("{STATE_DIR}/");
    let outside: Vec<String> = paths
        .iter()
        .filter(|p| !p.starts_with(&prefix))
        .cloned()
        .collect();
    if outside.is_empty() {
        Ok(())
    } else {
        Err(SyncError::OutsideState { paths: outside })
    }
}

/// Commits the staged state with the author date `at`; returns the commit id.
pub(super) async fn commit(clone: &Path, files: usize, at: SystemTime) -> Result<String, GitError> {
    let seconds = at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let date = format!("@{seconds} +0000");
    let body = format!("{files} files changed");
    run_str(
        Some(clone),
        &[
            "commit",
            "--date",
            &date,
            "-m",
            "chore(state): mirror Loom's state",
            "-m",
            &body,
        ],
    )
    .await?;
    run_str(Some(clone), &["rev-parse", "HEAD"]).await
}

/// `git push <remote> HEAD:<branch>`, never forced.
pub(super) async fn push(clone: &Path, remote: &str, branch: &str) -> Result<(), GitError> {
    let refspec = format!("HEAD:{branch}");
    run_network(
        Some(clone),
        &["push".as_ref(), remote.as_ref(), refspec.as_ref()],
        FETCH_LIMIT,
    )
    .await?;
    Ok(())
}

/// Whether a failed push was refused by the remote (Jann pushed meanwhile, or a hook declined),
/// as opposed to a git failure such as an unreachable remote.
///
/// The rule: git ran and failed, and its stderr has a ref status line `[rejected]` (a
/// non-fast-forward) or `[remote rejected]` (a server hook declined). Both are what git prints
/// for a push the remote refused; connection, authentication and spawn errors never contain them.
pub(super) fn is_rejection(error: &GitError) -> bool {
    matches!(error, GitError::Failed { stderr, .. }
        if stderr.contains("[rejected]") || stderr.contains("[remote rejected]"))
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-02.3
    #[test]
    fn only_state_paths_pass() {
        let ok = vec!["_state/web/SH-1.toml".to_owned()];
        assert!(check_only_state(&ok).is_ok());
    }

    // AC: TU-02.3
    #[test]
    fn a_path_outside_state_is_refused() {
        let paths = vec![
            "_state/web/SH-1.toml".to_owned(),
            "components/web/x.md".to_owned(),
            "_statefile".to_owned(),
        ];
        let Err(SyncError::OutsideState { paths }) = check_only_state(&paths) else {
            panic!("expected OutsideState");
        };
        assert_eq!(paths, ["components/web/x.md", "_statefile"]);
    }
}
