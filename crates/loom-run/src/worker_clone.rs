//! A run's clone before and after its worker starts (spec §10.7 point 1, decision 0058).
//!
//! Before the worker's container starts, the clone is Loom's own: [`UnstartedClone`] runs git in
//! it ([`UnstartedClone::git`]) for the setup (the `commit-msg` hook, the base commit, the
//! slicer's provisioning). Starting the worker consumes it ([`UnstartedClone::start`]) and leaves a
//! [`WorkerClone`], which has no path, no `Deref` and no git outside this crate: only the
//! launcher's mount and the capturer take its folder.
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

use std::path::{Path, PathBuf};

use crate::git::{self, GitError};
use crate::remove::remove_tree;
use crate::workspace::WorkspaceError;

/// A run's clone before its worker starts: Loom's own, set up with [`UnstartedClone::git`].
#[derive(Debug)]
pub struct UnstartedClone {
    run_dir: PathBuf,
    work: PathBuf,
}

impl UnstartedClone {
    /// The clone `work` inside the run directory `run_dir`.
    pub(crate) fn new(run_dir: PathBuf, work: PathBuf) -> Self {
        Self { run_dir, work }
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
        git::run_str(Some(&self.work), args).await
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
    /// The folder to mount into the worker's or the capture's container (or to run the local
    /// process in). Never a working directory of a host `git`.
    pub(crate) fn mount_source(&self) -> &Path {
        &self.work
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
