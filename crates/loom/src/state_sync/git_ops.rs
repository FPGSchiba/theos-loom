//! The git commands of one flush, all through the git CLI (T5) by `loom_run::git`.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use std::ffi::OsStr;

use loom_run::git::{FETCH_LIMIT, GitError, run, run_network};

use super::SyncError;

/// The directory Loom owns in the planning repo.
pub(super) const STATE_DIR: &str = "_state";

/// Config every command of the sync runs with, the local ones included.
///
/// `core.autocrlf` and `core.safecrlf` are off, so the user's setting never changes what the sync
/// stages (the clone is the sync's own, R-o). `gc.autoDetach` and `maintenance.autoDetach` are
/// off, so the auto maintenance a `git commit` starts runs attached: when a call runs to its end,
/// no git of the sync outlives it. A cancelled call or a killed Loom kills only the direct git
/// child (`kill_on_drop`, no process group for local commands), so an attached auto-gc it
/// started can be orphaned and hold a lock. Ruled: rare, the harm stays inside the sync's own
/// clone, and the next fetch plus `reset --hard` repairs it.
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

/// The arguments of one command: the pinned config, then `args`.
fn pinned<'a>(args: &'a [&'a str]) -> Vec<&'a OsStr> {
    PINNED.iter().chain(args).map(OsStr::new).collect()
}

/// Runs `git <pinned config> <args>` in `clone`.
async fn run_str(clone: Option<&Path>, args: &[&str]) -> Result<String, GitError> {
    run(clone, &pinned(args)).await
}

/// `git fetch <remote>`.
pub(super) async fn fetch(clone: &Path, remote: &str) -> Result<(), GitError> {
    run_network(Some(clone), &pinned(&["fetch", remote]), FETCH_LIMIT).await?;
    Ok(())
}

/// `git reset --hard <remote>/<branch>`: the clone is Loom's own, so nothing is lost.
pub(super) async fn reset_hard(clone: &Path, remote: &str, branch: &str) -> Result<(), GitError> {
    let target = format!("{remote}/{branch}");
    run_str(Some(clone), &["reset", "--hard", &target]).await?;
    Ok(())
}

/// Stages every change under `_state/`, additions, edits and deletions.
///
/// When `_state/` is gone from the worktree (render gave no files), `git add` would fail on a
/// pathspec that matches nothing, so the deletions are staged with `git rm --cached`, which
/// accepts that (`--ignore-unmatch`). Either way nothing outside `_state/` is staged.
pub(super) async fn stage_state(clone: &Path) -> Result<(), GitError> {
    if clone.join(STATE_DIR).exists() {
        run_str(Some(clone), &["add", "-A", "--", STATE_DIR]).await?;
    } else {
        run_str(
            Some(clone),
            &[
                "rm",
                "-r",
                "--cached",
                "--ignore-unmatch",
                "-q",
                "--",
                STATE_DIR,
            ],
        )
        .await?;
    }
    Ok(())
}

/// The staged paths, relative to the clone (`-z`: NUL-separated, so no path is quoted).
pub(super) async fn staged_paths(clone: &Path) -> Result<Vec<String>, GitError> {
    let out = run_str(Some(clone), &["diff", "--cached", "--name-only", "-z"]).await?;
    Ok(out
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect())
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

/// The author time (`%at`) of the newest commit on `<remote>/<branch>` that touches `_state/`,
/// or `None` when there is none (or its time can't be read). Call after a fetch.
pub(super) async fn last_state_commit(
    clone: &Path,
    remote: &str,
    branch: &str,
) -> Result<Option<SystemTime>, GitError> {
    let target = format!("{remote}/{branch}");
    let out = run_str(
        Some(clone),
        &["log", "-1", "--format=%at", &target, "--", STATE_DIR],
    )
    .await?;
    Ok(out
        .trim()
        .parse::<u64>()
        .ok()
        .map(|s| UNIX_EPOCH + std::time::Duration::from_secs(s)))
}

/// Commits the staged state with the author date `at`; returns the commit id.
///
/// Only the author date is set (`%at`), from the sync's clock; the committer date can't be set
/// without an environment parameter. The interval wait (R-q) therefore reads `%at`.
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
        &pinned(&["push", remote, &refspec]),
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
    matches!(error, GitError::Failed { stderr, .. } if is_rejection_stderr(stderr))
}

/// Whether git's stderr of a push has a rejected ref line.
fn is_rejection_stderr(stderr: &str) -> bool {
    stderr.contains("[rejected]") || stderr.contains("[remote rejected]")
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-02.3
    #[test]
    fn every_command_runs_auto_maintenance_attached() {
        let args = pinned(&["commit"]);
        for setting in ["gc.autoDetach=false", "maintenance.autoDetach=false"] {
            assert!(
                args.windows(2)
                    .any(|w| w[0] == OsStr::new("-c") && w[1] == OsStr::new(setting)),
                "missing -c {setting}"
            );
        }
    }

    // AC: TU-02.3
    #[test]
    fn rejection_is_told_from_other_failures() {
        assert!(is_rejection_stderr(
            " ! [rejected]        HEAD -> main (fetch first)"
        ));
        assert!(is_rejection_stderr(
            " ! [remote rejected] HEAD -> main (pre-receive hook declined)"
        ));
        assert!(!is_rejection_stderr(
            "fatal: unable to access 'https://x/r.git/': Could not resolve host: x"
        ));
    }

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
        let err = check_only_state(&paths).unwrap_err();
        assert!(
            matches!(&err, SyncError::OutsideState { paths }
                if paths == &["components/web/x.md", "_statefile"]),
            "{err:?}"
        );
    }
}
