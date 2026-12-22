//! The state sync: it mirrors the store's state into the planning repo's `_state/` and back.
//!
//! This module holds the types; `flush` has one flush, `git_ops` its git commands, `interval`
//! the wait between commits and `run` the loop that wakes on moves.

#[cfg(feature = "failpoints")]
mod crash_points;
mod flush;
mod git_ops;
pub mod interval;
mod locks;
mod run;
mod stories;

#[cfg(feature = "failpoints")]
pub use crash_points::CRASH_POINTS;
pub use flush::{PUSH_ATTEMPTS, StateSync};

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::{Duration, SystemTime};

use loom_plan::ReadError;
use loom_run::git::GitError;
use loom_store::StoreError;
use thiserror::Error;

/// A boxed, sendable future, the return type of [`Clock::sleep`].
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What one state sync needs to know.
#[derive(Debug, Clone)]
pub struct SyncConfig {
    /// The project whose state is synced.
    pub project: String,
    /// The local clone of the planning repo the sync writes in.
    pub clone: PathBuf,
    /// The git remote to fetch from and push to.
    pub remote: String,
    /// The branch of the planning repo that carries the state.
    pub branch: String,
    /// How long changes are collected before they are flushed.
    pub interval: Duration,
}

/// A state sync that did not complete.
#[derive(Debug, Error)]
pub enum SyncError {
    /// A git command failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// The planning token's variable is not set; only its name is said.
    #[error("the token variable `{var}` is not set")]
    MissingToken {
        /// The variable's name.
        var: String,
    },
    /// The store failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The planning repo could not be read.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// A file operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// The working tree has changes outside the state directory, which the sync never commits.
    #[error("changes outside the state directory: {paths:?}")]
    OutsideState {
        /// The paths, relative to the clone.
        paths: Vec<String>,
    },
    /// The planning repo is not the configured project's: its `loom.toml` is missing or names
    /// another project. Nothing is committed, so `_state/` is never wiped by a misread repo.
    #[error("the planning repo is project {found:?}, expected {expected:?}")]
    ProjectMismatch {
        /// The configured project.
        expected: String,
        /// The project id in the repo's `loom.toml`, when it has one.
        found: Option<String>,
    },
    /// The remote rejected the push on every attempt.
    #[error("the push was rejected {attempts} times")]
    PushRejected {
        /// How many attempts were made.
        attempts: u32,
    },
}

impl From<crate::git_auth::AuthError> for SyncError {
    fn from(error: crate::git_auth::AuthError) -> Self {
        match error {
            crate::git_auth::AuthError::MissingToken { var } => Self::MissingToken { var },
            crate::git_auth::AuthError::Git(e) => Self::Git(e),
        }
    }
}

/// The result of one flush.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlushOutcome {
    /// The state changed and was committed.
    Committed {
        /// The new commit's id.
        commit: String,
        /// How many files the commit changed.
        files: usize,
    },
    /// The state matched the repo; nothing was committed.
    Unchanged,
}

/// The sync's source of time: a seam so that tests move time by hand.
///
/// A seam instead of tokio's paused clock, because the sync reads commit times back from git
/// (`%at`), which a paused tokio clock cannot move. The sync writes a commit's author date from
/// [`Clock::now`] with `git commit --date`.
pub trait Clock: Send + Sync {
    /// The current wall-clock time.
    fn now(&self) -> SystemTime;
    /// A future that completes after `d`.
    fn sleep(&self, d: Duration) -> BoxFuture<'_, ()>;
}

/// The real clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn sleep(&self, d: Duration) -> BoxFuture<'_, ()> {
        Box::pin(tokio::time::sleep(d))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-02.3
    #[tokio::test]
    async fn the_system_clock_tells_the_time_and_sleeps() {
        let before = SystemTime::now();
        let clock = SystemClock;
        clock.sleep(Duration::ZERO).await;
        assert!(clock.now() >= before);
    }
}
