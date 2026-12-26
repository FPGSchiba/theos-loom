//! The per-run local clone of a shared mirror (spec §5.3 step 2, D3).
//!
//! One mirror per repository lives under `<data_dir>/mirrors`, fetched before each run. Each run
//! gets its own `git clone --local --no-hardlinks` of it under `<data_dir>/runs/<run>/work`, so no two runs ever
//! share a worktree.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use loom_core::run::RunId;
use thiserror::Error;

use crate::config::{RunConfig, RunSpec};
use crate::git::{self, GitError};
use crate::git_auth::{AuthError, GitAuth};
use crate::ident::short_hash;
use crate::remove::remove_tree;
use crate::worker_clone::UnstartedClone;
use crate::{kit, locks};

/// What a dropped mirror's name gets, before a unique suffix.
const DEAD: &str = ".dead-";

/// The clone could not be made.
#[derive(Debug, Error)]
pub enum WorkspaceError {
    /// A git command failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// The token variable of the repository is not set; only its name is said.
    #[error("the token variable `{var}` is not set")]
    MissingToken {
        /// The variable's name.
        var: String,
    },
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

impl From<AuthError> for WorkspaceError {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::MissingToken { var } => Self::MissingToken { var },
            AuthError::Git(e) => Self::Git(e),
        }
    }
}

/// `<data_dir>/runs`, where every run's directory lives: the runs root the guard refuses
/// (`clone_guard`).
#[must_use]
pub fn runs_root(config: &RunConfig) -> PathBuf {
    config.data_dir.join("runs")
}

/// Arms the guard (spec §10.7 point 2): registers [`runs_root`] so that no git of
/// [`crate::git`] and no read of [`crate::jsonl`] touches a run's clone. Idempotent;
/// [`crate::runner::Runner::new`] calls it, and the server calls it at its start, before any run.
pub fn guard_runs_root(config: &RunConfig) {
    crate::clone_guard::register(&runs_root(config));
}

/// The directory of `run`: `<data_dir>/runs/<run>`; the clone is its `work` subdirectory.
#[must_use]
pub fn run_dir(config: &RunConfig, run: RunId) -> PathBuf {
    runs_root(config).join(run.to_string())
}

/// The shared mirror of the repository at `repo_url`: `<data_dir>/mirrors/<hash of the url>.git`.
/// Its fetches hold [`crate::locks::lock`] of this path; so does anything that reads it while a
/// run may be fetching it (`loom::inspect`).
#[must_use]
pub fn mirror_path(data_dir: &Path, repo_url: &str) -> PathBuf {
    data_dir
        .join("mirrors")
        .join(format!("{}.git", short_hash(repo_url)))
}

/// The runs' own clones of the stories' repositories: [`Workspace::prepare`] makes one,
/// [`Workspace::sweep`] removes what a crashed Loom left.
#[derive(Debug)]
pub struct Workspace;

impl Workspace {
    /// Fetches the mirror, clones it for `run` and checks out the story branch; the clone is
    /// returned as an [`UnstartedClone`], Loom's own until its worker starts.
    ///
    /// The story branch is created from `origin/<default_branch>` when it does not exist yet.
    /// `origin` of the clone points at `spec.repo_url`, so a push goes to the real repository.
    /// `auth` signs the mirror's fetches in to it; neither the mirror nor the clone keeps anything of
    /// it.
    ///
    /// # Errors
    /// [`WorkspaceError`] when a git command or a directory operation fails; a half-made run
    /// directory is removed.
    pub async fn prepare(
        config: &RunConfig,
        run: RunId,
        spec: &RunSpec,
        auth: &GitAuth,
    ) -> Result<UnstartedClone, WorkspaceError> {
        if spec.repo_url.is_empty() || spec.repo_url.starts_with('-') {
            return Err(WorkspaceError::BadUrl(spec.repo_url.clone()));
        }
        for branch in [&spec.story_branch, &spec.default_branch] {
            if branch.is_empty() || branch.starts_with('-') {
                return Err(WorkspaceError::BadBranch(branch.clone()));
            }
        }
        let mirror = mirror_path(&config.data_dir, &spec.repo_url);
        let run_dir = run_dir(config, run);
        let work = run_dir.join("work");

        match clone_for_run(&mirror, &run_dir, work, spec, auth).await {
            Ok(clone) => Ok(clone),
            Err(error) => {
                if let Err(cleanup) = remove_tree(&run_dir).await {
                    tracing::warn!(%cleanup, run_dir = %run_dir.display(), "could not remove a failed run directory");
                }
                Err(error)
            }
        }
    }

    /// Removes what a Loom that crashed or restarted left in the data dir: every entry under
    /// `<data_dir>/runs` (each a full clone) unless the config keeps run directories
    /// (`keep_run_dirs`), dropped (`*.dead-*`) and half-made (`*.partial`) mirrors, and half-made
    /// kit checkouts. Mirrors and finished kit versions stay.
    ///
    /// The service calls it once at its start, after `PodmanLauncher::sweep` (so no container
    /// still holds a run's files) and before any run; it would delete the clones of runs that
    /// are still going.
    ///
    /// # Errors
    /// [`WorkspaceError::Io`] with the first entry that could not be listed or removed; the
    /// sweep still tries every other entry.
    pub async fn sweep(config: &RunConfig) -> Result<(), WorkspaceError> {
        let mut leftovers = if config.keep_run_dirs {
            Vec::new()
        } else {
            entries(&runs_root(config), |_| true).await?
        };
        leftovers.extend(
            entries(&config.data_dir.join("mirrors"), |name| {
                name.ends_with(".partial") || name.contains(DEAD)
            })
            .await?,
        );
        leftovers.extend(kit::partials(config).await?);
        let mut first = None;
        for path in leftovers {
            if let Err(error) = remove_entry(&path).await {
                tracing::warn!(%error, "could not sweep a leftover of the data dir");
                first.get_or_insert(error);
            }
        }
        first.map_or(Ok(()), Err)
    }
}

/// The entries of `dir` whose file name `keep` accepts; none when `dir` does not exist.
pub(crate) async fn entries(
    dir: &Path,
    keep: impl Fn(&str) -> bool,
) -> Result<Vec<PathBuf>, WorkspaceError> {
    let io = |source| WorkspaceError::Io {
        what: "read",
        path: dir.to_owned(),
        source,
    };
    let mut listing = match tokio::fs::read_dir(dir).await {
        Ok(listing) => listing,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io(error)),
    };
    let mut found = Vec::new();
    while let Some(entry) = listing.next_entry().await.map_err(io)? {
        if keep(&entry.file_name().to_string_lossy()) {
            found.push(entry.path());
        }
    }
    Ok(found)
}

/// Removes `path`, a directory with all it holds (read-only files and directories without
/// write or search permission included) or a file.
async fn remove_entry(path: &Path) -> Result<(), WorkspaceError> {
    let removed = if tokio::fs::symlink_metadata(path)
        .await
        .is_ok_and(|meta| meta.is_dir())
    {
        remove_tree(path).await
    } else {
        tokio::fs::remove_file(path).await
    };
    removed.map_err(|source| WorkspaceError::Io {
        what: "remove",
        path: path.to_owned(),
        source,
    })
}

async fn clone_for_run(
    mirror: &Path,
    run_dir: &Path,
    work: PathBuf,
    spec: &RunSpec,
    auth: &GitAuth,
) -> Result<UnstartedClone, WorkspaceError> {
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
    let clone = {
        // The fetch changes the mirror and the clone reads it: hold the lock for both.
        let _guard = locks::lock(mirror).await;
        refresh_mirror(mirror, url, auth, git::FETCH_LIMIT, git::CLONE_LIMIT).await?;
        UnstartedClone::clone_from(mirror, run_dir, work).await?
    };
    let origin_branch = format!("refs/remotes/origin/{}", spec.story_branch);
    let exists = clone
        .git(&["rev-parse", "--verify", "--quiet", &origin_branch])
        .await
        .is_ok();
    if exists {
        clone
            .git(&["switch", "--quiet", &spec.story_branch])
            .await?;
    } else {
        let start = format!("origin/{}", spec.default_branch);
        clone
            .git(&["switch", "--quiet", "-c", &spec.story_branch, &start])
            .await?;
    }
    clone
        .git(&["remote", "set-url", "origin", &spec.repo_url])
        .await?;
    Ok(clone)
}

/// Brings `mirror` up to date with `url`, or makes it: a fetch when it exists, else a first
/// clone. When the fetch fails for any reason (it timed out, or a git killed earlier left
/// `*.lock` files that make every later fetch fail), the mirror is dropped and cloned afresh,
/// once; when that clone fails too, its error is returned. The caller holds the mirror's lock.
async fn refresh_mirror(
    mirror: &Path,
    url: &OsStr,
    auth: &GitAuth,
    fetch_limit: Duration,
    clone_limit: Duration,
) -> Result<(), WorkspaceError> {
    if mirror.exists() {
        match fetch_mirror(mirror, auth, fetch_limit).await {
            Ok(()) => return Ok(()),
            // The mirror is fine; a first clone would lack the token too.
            Err(error @ WorkspaceError::MissingToken { .. }) => return Err(error),
            Err(error) => {
                tracing::warn!(%error, mirror = %mirror.display(), "the fetch failed; cloning the mirror afresh");
                drop_mirror(mirror).await?;
            }
        }
    }
    create_mirror(mirror, url, auth, clone_limit).await
}

/// Every object a mirror takes from its remote is checked (spec P05 §10.10 H4), on the fetch and
/// on the first clone. The clone is `--no-local`, so a remote that is a local path goes through
/// the same transport and the same check.
const FSCK: &str = "fetch.fsckObjects=true";

/// Fetches `mirror`, bounded by git's low-speed limits and `limit` ([`GitAuth::network`]).
async fn fetch_mirror(
    mirror: &Path,
    auth: &GitAuth,
    limit: Duration,
) -> Result<(), WorkspaceError> {
    // Run outside the mirror (`--git-dir`), so no process of the fetch has it as its working
    // directory and it can be dropped even while a killed fetch's helper still winds down.
    let args = [
        "--git-dir".as_ref(),
        mirror.as_os_str(),
        "-c".as_ref(),
        FSCK.as_ref(),
        "fetch".as_ref(),
        "--prune".as_ref(),
        "--quiet".as_ref(),
    ];
    auth.network(None, &args, limit).await?;
    Ok(())
}

/// Drops `mirror` at once: renames it to a unique `<mirror>.dead-<…>` sibling, so no later
/// prepare can take a half-deleted mirror for a good one, then removes every dead sibling of
/// it, this one and any an earlier failed removal left, best effort. A dead sibling that stays
/// is harmless: nothing reads it, and the next drop tries again.
async fn drop_mirror(mirror: &Path) -> Result<(), WorkspaceError> {
    static DROPS: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let mut name = mirror.as_os_str().to_owned();
    name.push(format!(
        "{DEAD}{}-{nanos}-{}",
        std::process::id(),
        DROPS.fetch_add(1, Ordering::Relaxed)
    ));
    let dead = PathBuf::from(name);
    tokio::fs::rename(mirror, &dead)
        .await
        .map_err(|source| WorkspaceError::Io {
            what: "rename",
            path: mirror.to_owned(),
            source,
        })?;
    remove_dead(mirror).await;
    Ok(())
}

/// Removes the dead siblings of `mirror`, best effort.
async fn remove_dead(mirror: &Path) {
    let (Some(parent), Some(own)) = (mirror.parent(), mirror.file_name()) else {
        return;
    };
    let mut prefix = own.to_owned();
    prefix.push(DEAD);
    let prefix = prefix.to_string_lossy().into_owned();
    let Ok(mut entries) = tokio::fs::read_dir(parent).await else {
        return;
    };
    while let Ok(Some(entry)) = entries.next_entry().await {
        if entry.file_name().to_string_lossy().starts_with(&prefix)
            && let Err(cleanup) = remove_dir(&entry.path()).await
        {
            tracing::warn!(%cleanup, "could not remove a dropped mirror");
        }
    }
}

/// Clones the mirror beside its final path and renames it, so a cancelled, crashed or timed-out
/// first clone never leaves a half mirror that later runs would take for a good one. The clone
/// is bounded by git's low-speed limits and `limit` ([`GitAuth::network`]).
async fn create_mirror(
    mirror: &Path,
    url: &OsStr,
    auth: &GitAuth,
    limit: Duration,
) -> Result<(), WorkspaceError> {
    let mut name = mirror.as_os_str().to_owned();
    name.push(".partial");
    let partial = PathBuf::from(name);
    if partial.exists() {
        remove_dir(&partial).await?;
    }
    let args = [
        "clone".as_ref(),
        "--mirror".as_ref(),
        // `clone -c` sets it in the mirror's own config, before the first fetch.
        "-c".as_ref(),
        FSCK.as_ref(),
        "--no-local".as_ref(),
        "--quiet".as_ref(),
        "--".as_ref(),
        url,
        partial.as_os_str(),
    ];
    if let Err(error) = auth.network(None, &args, limit).await {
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
    remove_tree(path)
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
        create_mirror(
            &mirror,
            repo.as_os_str(),
            &GitAuth::ambient(),
            git::CLONE_LIMIT,
        )
        .await
        .expect("mirror");
        // A server that accepts the connection and never answers.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = silent.local_addr().expect("addr").port();
        let url = format!("http://127.0.0.1:{port}/r.git");
        git_in(&mirror, &["remote", "set-url", "origin", &url]);
        git_in(&mirror, &["config", "remote.origin.proxy", ""]);

        let limit = Duration::from_secs(2);

        let fetched = tokio::time::timeout(
            Duration::from_secs(30),
            refresh_mirror(&mirror, OsStr::new(&url), &GitAuth::ambient(), limit, limit),
        )
        .await
        .expect("the fetch and the fresh clone end within their limits");

        assert!(
            matches!(fetched, Err(WorkspaceError::Git(GitError::TimedOut { .. }))),
            "{fetched:?}"
        );
        let left: Vec<_> = std::fs::read_dir(tmp.path())
            .expect("read")
            .map(|e| e.expect("entry").file_name())
            .collect();
        assert_eq!(
            left,
            vec!["repo"],
            "the mirror is dropped, nothing of it is left"
        );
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
            create_mirror(
                &mirror,
                OsStr::new(&url),
                &GitAuth::ambient(),
                Duration::from_secs(2),
            ),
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
