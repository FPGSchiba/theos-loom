//! Loom's clone of the planning repo, as everybody but the poller reads it.
//!
//! The poller resets the clone's work tree on every poll, so a reader that walks it meanwhile could see
//! one file of the old commit and the next one of the new. [`PlanningClone`] is the only way to the
//! files: it holds the poller's lock while it reads, and reads on a blocking thread, as a whole planning
//! repo is read from the disk.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use loom_plan::{PlanningRepo, ReadError};
use thiserror::Error;
use tokio::sync::Mutex;

/// The planning repo could not be read from Loom's clone.
#[derive(Debug, Error)]
pub enum PlanningError {
    /// There is no clone yet, or the last poll was cut short while it changed the files, which may be
    /// half at one commit and half at another; the next poll that works makes it whole.
    #[error("Loom's clone of the planning repo is not whole; the next poll makes it so")]
    NotWhole,
    /// The files are no planning repo.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// The reading task did not finish.
    #[error("reading the planning repo failed: {0}")]
    Task(#[from] tokio::task::JoinError),
}

/// What a poll leaves of the clone.
#[derive(Debug, Clone, Copy)]
pub(super) struct Left {
    /// The files are all of one commit.
    pub(super) whole: bool,
    /// No git was killed or failed in it since its locks were last removed.
    pub(super) clean: bool,
}

/// A handle on Loom's clone of the planning repo.
#[derive(Debug, Clone)]
pub struct PlanningClone {
    path: PathBuf,
    /// Held by whoever reads or changes the clone.
    left: Arc<Mutex<Left>>,
}

impl PlanningClone {
    /// The planning repo at `path` that nobody changes (a checkout that a caller made for it).
    #[must_use]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self::new(path.into(), true)
    }

    /// The clone at `path`, which is or is not whole.
    pub(super) fn new(path: PathBuf, whole: bool) -> Self {
        Self {
            path,
            left: Arc::new(Mutex::new(Left {
                whole,
                clean: whole,
            })),
        }
    }

    /// Where the clone is, for a message. Its files are read with [`PlanningClone::with`].
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The lock, for the poller.
    pub(super) fn lock(&self) -> &Mutex<Left> {
        &self.left
    }

    /// Runs `read` on the clone's folder on a blocking thread, while nothing changes it.
    ///
    /// # Errors
    /// [`PlanningError::NotWhole`] before the first poll and after one that was cut short; [`PlanningError::Task`] when `read`
    /// panics.
    pub async fn with<T: Send + 'static>(
        &self,
        read: impl FnOnce(&Path) -> T + Send + 'static,
    ) -> Result<T, PlanningError> {
        let guard = Arc::clone(&self.left).lock_owned().await;
        if !guard.whole {
            return Err(PlanningError::NotWhole);
        }
        let path = self.path.clone();
        // The lock goes with the task: a caller that is dropped does not let the poller in while the
        // thread still reads.
        let done = tokio::task::spawn_blocking(move || {
            let done = read(&path);
            drop(guard);
            done
        });
        Ok(done.await?)
    }

    /// Reads the whole planning repo.
    ///
    /// # Errors
    /// As [`PlanningClone::with`]; [`PlanningError::Read`] when it is no planning repo.
    pub async fn read(&self) -> Result<PlanningRepo, PlanningError> {
        Ok(self.with(loom_plan::read).await??)
    }
}
