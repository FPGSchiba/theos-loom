//! The git commands of one flush, all through the git CLI (T5) by `loom_run::git`.

use std::collections::BTreeSet;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use std::ffi::OsStr;

use loom_run::git::{FETCH_LIMIT, GitError, run, run_bytes};

use super::SyncError;
use crate::git_auth::{AuthError, GitAuth};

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
pub(super) async fn fetch(auth: &GitAuth, clone: &Path, remote: &str) -> Result<(), AuthError> {
    auth.network(Some(clone), &pinned(&["fetch", remote]), FETCH_LIMIT)
        .await?;
    Ok(())
}

/// `git reset --hard <remote>/<branch>`: the clone is Loom's own, so nothing is lost.
pub(super) async fn reset_hard(clone: &Path, remote: &str, branch: &str) -> Result<(), GitError> {
    let target = format!("refs/remotes/{remote}/{branch}");
    run_str(Some(clone), &["reset", "--hard", &target]).await?;
    Ok(())
}

/// Stages every change under `_state/`, additions, edits and deletions.
///
/// When `_state/` is gone from the worktree (render gave no files), `git add` would fail on a
/// pathspec that matches nothing, so the deletions are staged with `git rm --cached`, which
/// accepts that (`--ignore-unmatch`). Besides `_state/`, only the exact `paths` are staged (the
/// compliance story files of the flush, spec P06 §5.11).
pub(super) async fn stage_state(clone: &Path, paths: &[String]) -> Result<(), GitError> {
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
    if !paths.is_empty() {
        let mut args = vec!["add", "--"];
        args.extend(paths.iter().map(String::as_str));
        run_str(Some(clone), &args).await?;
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

/// What a flush may stage besides `_state/` (spec P06 §5.11).
#[derive(Debug, Default, Clone)]
pub(super) struct Allowed {
    /// Files the flush adds: the paths of recorded compliance stories.
    pub(super) added: BTreeSet<String>,
    /// Files the flush edits: recorded stories to drop, whose base blob matched.
    pub(super) dropped: BTreeSet<String>,
}

/// Refuses paths that are neither under `_state/` nor allowed: the sync never commits them.
///
/// # Errors
/// [`SyncError::OutsideState`] listing the paths that are not allowed.
pub(super) fn check_allowed(paths: &[String], allowed: &Allowed) -> Result<(), SyncError> {
    let prefix = format!("{STATE_DIR}/");
    let outside: Vec<String> = paths
        .iter()
        .filter(|p| !p.starts_with(&prefix))
        .filter(|p| !allowed.added.contains(*p) && !allowed.dropped.contains(*p))
        .cloned()
        .collect();
    if outside.is_empty() {
        Ok(())
    } else {
        Err(SyncError::OutsideState { paths: outside })
    }
}

/// The blob id of `path` at `HEAD`, `None` when `HEAD` has no such file. Call after a reset.
///
/// `git ls-tree` prints nothing for an absent path and fails on any other trouble (a corrupt or
/// missing object), so only an absent file is `None`; `rev-parse` fails alike for both.
///
/// # Errors
/// [`GitError`] when git fails.
pub(super) async fn blob_at_head(clone: &Path, path: &str) -> Result<Option<String>, GitError> {
    let listed = run_str(
        Some(clone),
        &["ls-tree", "-z", "--full-tree", "HEAD", "--", path],
    )
    .await?;
    Ok(blob_of_entry(&listed, path))
}

/// The blob id in `listed`, one `git ls-tree -z` entry, when it is the blob at `path`.
fn blob_of_entry(listed: &str, path: &str) -> Option<String> {
    let (meta, name) = listed.split_once('\t')?;
    if name.trim_end_matches('\0') != path {
        return None;
    }
    match meta.split_whitespace().collect::<Vec<_>>()[..] {
        [_, "blob", id] => Some(id.to_owned()),
        _ => None,
    }
}

/// The content of `path` at `HEAD`, `None` when `HEAD` has no such file. Call after a reset.
pub(super) async fn show_at_head(clone: &Path, path: &str) -> Result<Option<Vec<u8>>, GitError> {
    if blob_at_head(clone, path).await?.is_none() {
        return Ok(None);
    }
    let spec = format!("HEAD:{path}");
    run_bytes(Some(clone), &pinned(&["show", &spec]))
        .await
        .map(Some)
}

/// The blob id git would give the file `path` of the worktree.
pub(super) async fn hash_object(clone: &Path, path: &str) -> Result<String, GitError> {
    run_str(Some(clone), &["hash-object", "--", path]).await
}

/// The author time (`%at`) of the newest commit on `<remote>/<branch>` that touches `_state/`,
/// or `None` when there is none (or its time can't be read). Call after a fetch.
pub(super) async fn last_state_commit(
    clone: &Path,
    remote: &str,
    branch: &str,
) -> Result<Option<SystemTime>, GitError> {
    let target = format!("refs/remotes/{remote}/{branch}");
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
/// without an environment parameter. The interval wait (R-q) therefore reads `%at`. `notes` are
/// added as paragraphs of the message (the compliance stories the commit adds or drops).
pub(super) async fn commit(
    clone: &Path,
    files: usize,
    at: SystemTime,
    notes: &[String],
) -> Result<String, GitError> {
    let seconds = at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let date = format!("@{seconds} +0000");
    let body = format!("{files} files changed");
    let mut args = vec![
        "commit",
        "--date",
        &date,
        "-m",
        "chore(state): mirror Loom's state",
        "-m",
        &body,
    ];
    for note in notes {
        args.extend(["-m", note]);
    }
    run_str(Some(clone), &args).await?;
    run_str(Some(clone), &["rev-parse", "HEAD"]).await
}

/// `git push <remote> HEAD:<branch>`, never forced.
pub(super) async fn push(
    auth: &GitAuth,
    clone: &Path,
    remote: &str,
    branch: &str,
) -> Result<(), AuthError> {
    let refspec = format!("HEAD:refs/heads/{branch}");
    auth.network(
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
        assert!(check_allowed(&ok, &Allowed::default()).is_ok());
    }

    // AC: TU-02.3
    #[test]
    fn a_path_outside_state_is_refused() {
        let paths = vec![
            "_state/web/SH-1.toml".to_owned(),
            "components/web/x.md".to_owned(),
            "_statefile".to_owned(),
        ];
        let err = check_allowed(&paths, &Allowed::default()).unwrap_err();
        assert!(
            matches!(&err, SyncError::OutsideState { paths }
                if paths == &["components/web/x.md", "_statefile"]),
            "{err:?}"
        );
    }

    /// A repository whose `HEAD` has `dir/file.md`.
    fn repo() -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let git = |args: &[&str]| -> Result<(), Box<dyn std::error::Error>> {
            let out = std::process::Command::new("git")
                .current_dir(dir.path())
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(args)
                .output()?;
            assert!(out.status.success(), "{out:?}");
            Ok(())
        };
        git(&["init", "-q"])?;
        std::fs::create_dir(dir.path().join("dir"))?;
        std::fs::write(dir.path().join("dir/file.md"), "story\n")?;
        git(&["add", "."])?;
        git(&["commit", "-q", "-m", "x"])?;
        Ok(dir)
    }

    // AC: TU-06.4
    #[tokio::test]
    async fn a_blob_at_head_is_found_and_an_absent_path_is_none() {
        let dir = repo().unwrap();
        let blob = blob_at_head(dir.path(), "dir/file.md").await.unwrap();
        assert_eq!(blob.map(|b| b.len()), Some(40));
        assert_eq!(blob_at_head(dir.path(), "dir/none.md").await.unwrap(), None);
        // A directory is no file.
        assert_eq!(blob_at_head(dir.path(), "dir").await.unwrap(), None);
    }

    // AC: TU-06.4
    #[tokio::test]
    async fn a_git_failure_at_head_is_an_error_not_an_absent_file() {
        let dir = repo().unwrap();
        // The tree of `dir` is lost: git can't tell whether the file is there.
        let tree = run_str(Some(dir.path()), &["rev-parse", "HEAD:dir"])
            .await
            .unwrap();
        let object = dir
            .path()
            .join(".git/objects")
            .join(&tree[..2])
            .join(&tree[2..]);
        std::fs::remove_file(object).unwrap();
        let err = blob_at_head(dir.path(), "dir/file.md").await.unwrap_err();
        assert!(matches!(err, GitError::Failed { .. }), "{err:?}");
    }

    // AC: TU-06.4
    #[test]
    fn an_entry_of_another_path_is_no_blob() {
        assert_eq!(blob_of_entry("100644 blob abc\tother.md\0", "x.md"), None);
        assert_eq!(blob_of_entry("", "x.md"), None);
    }

    // AC: TU-06.4
    #[test]
    fn allowed_story_paths_pass_and_nothing_else() {
        let story = "components/web/backlog/story-compliance-files-1.md".to_owned();
        let allowed = Allowed {
            added: BTreeSet::from([story.clone()]),
            dropped: BTreeSet::new(),
        };
        assert!(check_allowed(&[story], &allowed).is_ok());
        let err = check_allowed(&["README.md".to_owned()], &allowed).unwrap_err();
        assert!(matches!(err, SyncError::OutsideState { .. }), "{err:?}");
    }
}
