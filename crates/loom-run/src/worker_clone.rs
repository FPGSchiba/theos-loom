//! A run's clone before and after its worker starts (spec §10.7 point 1, decision 0058).
//!
//! Before the worker's container starts, the clone is Loom's own: [`UnstartedClone`] runs git in
//! it ([`UnstartedClone::git`]) for the setup (the `commit-msg` hook, the base commit, the
//! slicer's provisioning). Starting the worker consumes it ([`UnstartedClone::start`]) and leaves a
//! [`WorkerClone`], which has no path, no `Deref` and no git outside this crate: only the
//! launcher's mount and the capturer take its folder.
//!
//! This module is the one way past the guard of [`crate::git`] (`clone_guard`, spec §10.7 point
//! 2): [`UnstartedClone::clone_from`] and [`UnstartedClone::git`] run git under the runs root, and
//! nothing else in Loom may. Even they are checked: they may name their own run directory, and no
//! other under the runs root.
//!
//! An `UnstartedClone` can't be used after its start:
//!
//! ```compile_fail,E0382
//! async fn setup_after_start(clone: loom_run::UnstartedClone) {
//!     let _worker = clone.start();
//!     let _ = clone.git(&["status"]).await;
//! }
//! ```
//!
//! A `WorkerClone` gives no path outside the crate:
//!
//! ```compile_fail,E0624
//! fn path_of(clone: &loom_run::WorkerClone) -> &std::path::Path {
//!     clone.mount_source()
//! }
//! ```
//!
//! ```compile_fail,E0599
//! fn path_of(clone: &loom_run::WorkerClone) -> &std::path::Path {
//!     clone.as_path()
//! }
//! ```
//!
//! ```compile_fail,E0308
//! fn path_of(clone: &loom_run::WorkerClone) -> &std::path::Path {
//!     clone
//! }
//! ```
//!
//! ```compile_fail,E0599
//! async fn git_in(clone: &loom_run::WorkerClone) {
//!     let _ = clone.git(&["status"]).await;
//! }
//! ```

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use loom_core::run::RunId;

use crate::config::RunConfig;
use crate::git::{self, GitError};
use crate::remove::remove_tree;
use crate::workspace::{WORK, WorkspaceError, run_dir};

/// A run's clone before its worker starts: Loom's own, set up with [`UnstartedClone::git`].
#[derive(Debug)]
pub struct UnstartedClone {
    run_dir: PathBuf,
    work: PathBuf,
}

impl UnstartedClone {
    /// Makes the clone `work` inside the run directory `run_dir`: a `git clone --local
    /// --no-hardlinks` of `mirror`, past the guard. The caller holds the mirror's lock.
    ///
    /// Without tags, now and in the clone's later fetches: a worker can push one, and a tag named
    /// `origin/main` or as a story's branch would make the names of the setup, and the worker's own,
    /// ambiguous in every later run.
    ///
    /// # Errors
    /// [`GitError`] when git cannot start or fails.
    pub(crate) async fn clone_from(
        mirror: &Path,
        run_dir: &Path,
        work: PathBuf,
    ) -> Result<Self, GitError> {
        let args = [
            "clone".as_ref(),
            "--local".as_ref(),
            // Copy the objects: hard links would let a run rewrite the shared mirror (decision 0026).
            "--no-hardlinks".as_ref(),
            "--no-tags".as_ref(),
            "--quiet".as_ref(),
            "--".as_ref(),
            mirror.as_os_str(),
            work.as_os_str(),
        ];
        git::run_unstarted(run_dir, None, &args).await?;
        Ok(Self {
            run_dir: run_dir.to_owned(),
            work,
        })
    }

    /// The clone's folder, for the setup before the start (files written into it, the run's
    /// layout). It stays Loom's own only until [`UnstartedClone::start`].
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.work
    }

    /// Runs `git <args>` in the clone and returns its trimmed stdout: the setup before the start.
    ///
    /// # Errors
    /// [`GitError`] when git cannot start or fails.
    pub async fn git(&self, args: &[&str]) -> Result<String, GitError> {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        git::run_unstarted(&self.run_dir, Some(&self.work), &args).await
    }

    /// Hands the clone to its worker. Called only by a launcher, right before the worker's
    /// container (or process) starts; from then on Loom treats the clone as data only.
    #[must_use]
    pub fn start(self) -> WorkerClone {
        WorkerClone { work: self.work }
    }

    /// Deletes the run directory, the clone included, without starting it.
    ///
    /// # Errors
    /// [`WorkspaceError::Io`] when it cannot be deleted.
    pub async fn remove(self) -> Result<(), WorkspaceError> {
        remove_tree(&self.run_dir)
            .await
            .map_err(|source| WorkspaceError::Io {
                what: "remove",
                path: self.run_dir.clone(),
                source,
            })
    }
}

/// A run's clone after its worker started: data only. Its folder reaches the launcher's mount
/// and the capturer, nothing else; its `Debug` doesn't show it either.
#[derive(Clone)]
pub struct WorkerClone {
    work: PathBuf,
}

impl std::fmt::Debug for WorkerClone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkerClone").finish_non_exhaustive()
    }
}

impl WorkerClone {
    /// The clone of `run`, whose worker has ended, found again by the run's id: for the capture, also
    /// in another process than the one that ran the worker. `None` when it is gone.
    #[must_use]
    pub fn ended(config: &RunConfig, run: RunId) -> Option<Self> {
        let work = run_dir(config, run).join(WORK);
        std::fs::symlink_metadata(&work)
            .is_ok_and(|meta| meta.is_dir())
            .then_some(Self { work })
    }

    /// The folder to mount into the worker's or the capture's container (or to run the local
    /// process in). Never a working directory of a host `git`.
    pub(crate) fn mount_source(&self) -> &Path {
        &self.work
    }
}

#[cfg(test)]
impl UnstartedClone {
    /// A clone at `work` in `run_dir` that already exists, for the unit tests of its setup.
    pub(crate) fn new(run_dir: PathBuf, work: PathBuf) -> Self {
        Self { run_dir, work }
    }
}

#[cfg(test)]
impl WorkerClone {
    /// A clone at `work`, for the unit tests of the launchers and the capturers.
    pub(crate) fn at(work: impl Into<PathBuf>) -> Self {
        Self { work: work.into() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_clone_shows_no_path() {
        let text = format!("{:?}", WorkerClone::at("/data/runs/r/work"));
        assert_eq!(text, "WorkerClone { .. }");
    }
}
