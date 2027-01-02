//! The per-run local clone of a shared mirror (spec §5.3 step 2, D3).
//!
//! One mirror per repository lives under `<data_dir>/mirrors`, fetched before each run. Each run
//! gets its own `git clone --local --no-hardlinks` of it under `<data_dir>/runs/<run>/work`, so no two runs ever
//! share a worktree.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::hash::BuildHasher;
use std::path::{Path, PathBuf};

use loom_core::run::RunId;
use thiserror::Error;

use crate::config::{RunConfig, RunSpec};
use crate::git::{self, GitError};
use crate::git_auth::{AuthError, GitAuth};
use crate::ident::short_hash;
use crate::mirror::{self, DEAD, PARTIAL};
use crate::remove::remove_tree;
use crate::worker_clone::UnstartedClone;
use crate::{kit, locks};

/// The clone could not be made.
#[derive(Debug, Error)]
pub enum WorkspaceError {
    /// A git command that talks to the repository failed: the mirror's clone or fetch.
    #[error(transparent)]
    Git(#[from] GitError),
    /// A git command on this machine failed: the run's clone of the mirror.
    #[error(transparent)]
    Local(GitError),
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
    /// The repository has no branch of the component's default branch name.
    #[error("the repository has no default branch {0:?}")]
    NoDefaultBranch(String),
}

impl From<AuthError> for WorkspaceError {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::MissingToken { var } => Self::MissingToken { var },
            AuthError::Git(e) => Self::Git(e),
        }
    }
}

/// The clone's folder in its run's directory.
pub(crate) const WORK: &str = "work";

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
        let work = run_dir.join(WORK);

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
    /// `<data_dir>/runs` (each a full clone) but those of the runs in `keep`, whose work is not
    /// captured yet, and none when the config keeps run directories (`keep_run_dirs`); dropped
    /// (`*.dead-*`) and half-made (`*.partial`) mirrors, and half-made kit checkouts. Mirrors and
    /// finished kit versions stay.
    ///
    /// The service calls it once at its start, after `PodmanLauncher::sweep` (so no container
    /// still holds a run's files) and before any run; it would delete the clones of runs that
    /// are still going.
    ///
    /// # Errors
    /// [`WorkspaceError::Io`] with the first entry that could not be listed or removed; the
    /// sweep still tries every other entry.
    pub async fn sweep(config: &RunConfig, keep: &HashSet<RunId>) -> Result<(), WorkspaceError> {
        let mut first = None;
        // A mirror that a killed swap set aside comes back before any leftover goes.
        if let Err(error) = mirror::restore_all(&config.data_dir.join("mirrors")).await {
            first = Some(error);
        }
        if !config.keep_run_dirs
            && let Err(error) = sweep_folders(&runs_root(config), keep).await
        {
            first.get_or_insert(error);
        }
        let mut leftovers = entries(&config.data_dir.join("mirrors"), |name| {
            name.ends_with(PARTIAL) || name.contains(DEAD)
        })
        .await?;
        // The only copy of a mirror that could not be put back stays where it is.
        leftovers.retain(|path| !mirror::is_only_copy(path));
        leftovers.extend(kit::partials(config).await?);
        if let Err(error) = remove_all(leftovers).await {
            first.get_or_insert(error);
        }
        first.map_or(Ok(()), Err)
    }
}

/// Removes everything in `dir`, a folder with one entry per run named by its id, but the entries of
/// the runs in `keep`; `dir` itself goes too when nothing is left in it. A `dir` that does not exist
/// is fine.
///
/// # Errors
/// [`WorkspaceError::Io`] with the first entry that could not be listed or removed; the others are
/// tried all the same.
pub async fn sweep_folders(
    dir: &Path,
    keep: &HashSet<RunId, impl BuildHasher>,
) -> Result<(), WorkspaceError> {
    let kept: HashSet<String> = keep.iter().map(ToString::to_string).collect();
    let swept = remove_all(entries(dir, |name| !kept.contains(name)).await?).await;
    // Only an empty folder goes this way.
    let _ = tokio::fs::remove_dir(dir).await;
    swept
}

/// Removes each of `paths`; the first error, after all were tried.
async fn remove_all(paths: Vec<PathBuf>) -> Result<(), WorkspaceError> {
    let mut first = None;
    for path in paths {
        if let Err(error) = remove_entry(&path).await {
            tracing::warn!(%error, "could not sweep a leftover of the data dir");
            first.get_or_insert(error);
        }
    }
    first.map_or(Ok(()), Err)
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
        mirror::refresh_mirror(mirror, url, auth, git::FETCH_LIMIT, git::CLONE_LIMIT).await?;
        UnstartedClone::clone_from(mirror, run_dir, work)
            .await
            .map_err(WorkspaceError::Local)?
    };
    let local = WorkspaceError::Local;
    let origin_branch = format!("refs/remotes/origin/{}", spec.story_branch);
    let exists = clone
        .git(&["rev-parse", "--verify", "--quiet", &origin_branch])
        .await
        .is_ok();
    // By whole names: a branch may be named like another's short name.
    let start = if exists {
        origin_branch
    } else {
        let default = format!("refs/remotes/origin/{}", spec.default_branch);
        clone
            .git(&["rev-parse", "--verify", "--quiet", &default])
            .await
            .map_err(|error| match error {
                GitError::Failed { .. } => {
                    WorkspaceError::NoDefaultBranch(spec.default_branch.clone())
                }
                GitError::Spawn { .. }
                | GitError::WorkerClone { .. }
                | GitError::TimedOut { .. } => WorkspaceError::Local(error),
            })?;
        default
    };
    clone
        .git(&["switch", "--quiet", "-C", &spec.story_branch, &start])
        .await
        .map_err(local)?;
    clone
        .git(&["remote", "set-url", "origin", &spec.repo_url])
        .await
        .map_err(local)?;
    Ok(clone)
}
