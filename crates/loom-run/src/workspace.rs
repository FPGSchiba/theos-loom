//! The per-run local clone of a shared mirror (spec §5.3 step 2, D3).
//!
//! One mirror per repository lives under `<data_dir>/mirrors`, fetched before each run. Each run
//! gets its own `git clone --local --no-hardlinks` of it under `<data_dir>/runs/<run>/work`, so no two runs ever
//! share a worktree.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use loom_core::run::RunId;
use thiserror::Error;

use crate::config::{RunConfig, RunSpec};
use crate::git::{self, GitError};
use crate::ident::short_hash;
use crate::locks;

/// The clone could not be made.
#[derive(Debug, Error)]
pub enum WorkspaceError {
    /// A git command failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// A directory could not be created or removed.
    #[error("{what} {path}: {source}")]
    Io {
        /// What was being done.
        what: &'static str,
        /// The path involved.
        path: PathBuf,
        /// The operating system's error.
        #[source]
        source: std::io::Error,
    },
    /// A branch name that git would read as an option.
    #[error("invalid branch name {0:?}")]
    BadBranch(String),
    /// A repository URL that git would read as an option.
    #[error("invalid repository url {0:?}")]
    BadUrl(String),
}

/// The directory of `run`: `<data_dir>/runs/<run>`; the clone is its `work` subdirectory.
#[must_use]
pub fn run_dir(config: &RunConfig, run: RunId) -> PathBuf {
    config.data_dir.join("runs").join(run.to_string())
}

/// A run's own clone of the story's repository.
#[derive(Debug)]
pub struct Workspace {
    run_dir: PathBuf,
    work: PathBuf,
}

impl Workspace {
    /// Fetches the mirror, clones it for `run` and checks out the story branch.
    ///
    /// The story branch is created from `origin/<default_branch>` when it does not exist yet.
    /// `origin` of the clone points at `spec.repo_url`, so a push goes to the real repository.
    ///
    /// # Errors
    /// [`WorkspaceError`] when a git command or a directory operation fails; a half-made run
    /// directory is removed.
    pub async fn prepare(
        config: &RunConfig,
        run: RunId,
        spec: &RunSpec,
    ) -> Result<Self, WorkspaceError> {
        if spec.repo_url.is_empty() || spec.repo_url.starts_with('-') {
            return Err(WorkspaceError::BadUrl(spec.repo_url.clone()));
        }
        for branch in [&spec.story_branch, &spec.default_branch] {
            if branch.is_empty() || branch.starts_with('-') {
                return Err(WorkspaceError::BadBranch(branch.clone()));
            }
        }
        let mirror = config
            .data_dir
            .join("mirrors")
            .join(format!("{}.git", short_hash(&spec.repo_url)));
        let run_dir = run_dir(config, run);
        let work = run_dir.join("work");

        if let Err(error) = clone_for_run(&mirror, &run_dir, &work, spec).await {
            if let Err(cleanup) = tokio::fs::remove_dir_all(&run_dir).await {
                tracing::warn!(%cleanup, run_dir = %run_dir.display(), "could not remove a failed run directory");
            }
            return Err(error);
        }
        Ok(Self { run_dir, work })
    }

    /// The clone's directory, the worktree of the run.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.work
    }

    /// Deletes the run directory, the clone included.
    ///
    /// # Errors
    /// [`WorkspaceError::Io`] when it cannot be deleted.
    pub async fn remove(self) -> Result<(), WorkspaceError> {
        tokio::fs::remove_dir_all(&self.run_dir)
            .await
            .map_err(|source| WorkspaceError::Io {
                what: "remove",
                path: self.run_dir.clone(),
                source,
            })
    }
}

async fn clone_for_run(
    mirror: &Path,
    run_dir: &Path,
    work: &Path,
    spec: &RunSpec,
) -> Result<(), WorkspaceError> {
    let parent = mirror.parent().unwrap_or(mirror);
    for dir in [parent, run_dir] {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|source| WorkspaceError::Io {
                what: "create",
                path: dir.to_owned(),
                source,
            })?;
    }
    let url = OsStr::new(&spec.repo_url);
    {
        // The fetch changes the mirror and the clone reads it: hold the lock for both.
        let _guard = locks::lock(mirror).await;
        if mirror.exists() {
            fetch_mirror(mirror, git::FETCH_LIMIT).await?;
        } else {
            create_mirror(mirror, url, git::CLONE_LIMIT).await?;
        }
        let args = [
            "clone".as_ref(),
            "--local".as_ref(),
            // Copy the objects: hard links would let a run rewrite the shared mirror (decision 0026).
            "--no-hardlinks".as_ref(),
            "--quiet".as_ref(),
            "--".as_ref(),
            mirror.as_os_str(),
            work.as_os_str(),
        ];
        git::run(None, &args).await?;
    }
    let origin_branch = format!("refs/remotes/origin/{}", spec.story_branch);
    let exists = git::run_str(
        Some(work),
        &["rev-parse", "--verify", "--quiet", &origin_branch],
    )
    .await
    .is_ok();
    if exists {
        git::run_str(Some(work), &["switch", "--quiet", &spec.story_branch]).await?;
    } else {
        let start = format!("origin/{}", spec.default_branch);
        git::run_str(
            Some(work),
            &["switch", "--quiet", "-c", &spec.story_branch, &start],
        )
        .await?;
    }
    git::run(
        Some(work),
        &[
            "remote".as_ref(),
            "set-url".as_ref(),
            "origin".as_ref(),
            url,
        ],
    )
    .await?;
    Ok(())
}

/// Fetches `mirror`, killing git when it stalls or runs past `limit`.
///
/// A stalled HTTPS transfer is ended by git's own low-speed limits; anything else that hangs
/// by `limit`. A git that was killed may leave `*.lock` files behind, so on a time-out the mirror
/// is removed: the next prepare clones a fresh one through the `.partial` path.
async fn fetch_mirror(mirror: &Path, limit: Duration) -> Result<(), WorkspaceError> {
    // Run outside the mirror (`--git-dir`), so no process of the fetch has it as its working
    // directory and it can be removed even while a killed fetch's helper still winds down.
    let args = [
        "--git-dir".as_ref(),
        mirror.as_os_str(),
        "fetch".as_ref(),
        "--prune".as_ref(),
        "--quiet".as_ref(),
    ];
    match git::run_network(None, &args, limit).await {
        Ok(_) => Ok(()),
        Err(error @ GitError::TimedOut { .. }) => {
            if let Err(cleanup) = remove_dir(mirror).await {
                tracing::warn!(%cleanup, mirror = %mirror.display(), "could not remove a mirror after a timed-out fetch");
            }
            Err(error.into())
        }
        Err(error) => Err(error.into()),
    }
}

/// Clones the mirror beside its final path and renames it, so a cancelled, crashed or timed-out
/// first clone never leaves a half mirror that later runs would take for a good one. The clone
/// is bounded by git's low-speed limits and `limit` ([`git::run_network`]).
async fn create_mirror(mirror: &Path, url: &OsStr, limit: Duration) -> Result<(), WorkspaceError> {
    let mut name = mirror.as_os_str().to_owned();
    name.push(".partial");
    let partial = PathBuf::from(name);
    if partial.exists() {
        remove_dir(&partial).await?;
    }
    let args = [
        "clone".as_ref(),
        "--mirror".as_ref(),
        "--quiet".as_ref(),
        "--".as_ref(),
        url,
        partial.as_os_str(),
    ];
    if let Err(error) = git::run_network(None, &args, limit).await {
        // Best effort: the error that matters is the clone's. A partial left here is removed
        // by the next first clone.
        let _ = remove_dir(&partial).await;
        return Err(error.into());
    }
    tokio::fs::rename(&partial, mirror)
        .await
        .map_err(|source| WorkspaceError::Io {
            what: "rename",
            path: partial.clone(),
            source,
        })
}

async fn remove_dir(path: &Path) -> Result<(), WorkspaceError> {
    tokio::fs::remove_dir_all(path)
        .await
        .map_err(|source| WorkspaceError::Io {
            what: "remove",
            path: path.to_owned(),
            source,
        })
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    fn git_in(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }

    // AC: TU-03.1
    #[tokio::test]
    async fn a_stalled_fetch_times_out_and_drops_the_mirror() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).expect("repo dir");
        git_in(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "a").expect("write");
        git_in(&repo, &["add", "."]);
        git_in(
            &repo,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "a",
            ],
        );
        let mirror = tmp.path().join("mirror.git");
        create_mirror(&mirror, repo.as_os_str(), git::CLONE_LIMIT)
            .await
            .expect("mirror");
        // A server that accepts the connection and never answers.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = silent.local_addr().expect("addr").port();
        let url = format!("http://127.0.0.1:{port}/r.git");
        git_in(&mirror, &["remote", "set-url", "origin", &url]);
        git_in(&mirror, &["config", "remote.origin.proxy", ""]);

        let fetched = tokio::time::timeout(
            Duration::from_secs(30),
            fetch_mirror(&mirror, Duration::from_secs(2)),
        )
        .await
        .expect("the fetch ends within its limit");

        assert!(
            matches!(fetched, Err(WorkspaceError::Git(GitError::TimedOut { .. }))),
            "{fetched:?}"
        );
        assert!(!mirror.exists(), "the next prepare clones a fresh mirror");
        drop(silent);
    }

    // AC: TU-03.1
    #[tokio::test]
    async fn a_stalled_first_clone_times_out_and_leaves_no_mirror() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = silent.local_addr().expect("addr").port();
        let url = format!("http://127.0.0.1:{port}/r.git");
        let mirror = tmp.path().join("mirror.git");

        let created = tokio::time::timeout(
            Duration::from_secs(30),
            create_mirror(&mirror, OsStr::new(&url), Duration::from_secs(2)),
        )
        .await
        .expect("the clone ends within its limit");

        assert!(
            matches!(created, Err(WorkspaceError::Git(GitError::TimedOut { .. }))),
            "{created:?}"
        );
        assert!(!mirror.exists(), "no mirror");
        assert!(
            !tmp.path().join("mirror.git.partial").exists(),
            "no partial mirror"
        );
        drop(silent);
    }
}
