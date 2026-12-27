//! The planning poller (spec P05 R-q): its own clone of the planning repo, fetched and read on
//! every poll, with a content hash for each epic and story.
//!
//! The clone is the poller's own, under `<data_dir>/planning`; the state sync keeps another
//! (P02 R-o). Two polls at once would fetch into the same clone, so [`Poller::poll`] holds a
//! `tokio` mutex for the whole fetch, read and hash: the second waits and then sees the first's
//! result on the remote. Git runs through `loom_run::git` (T5).
//!
//! The poller keeps the latest poll ([`Poller::latest`]), whoever asked for it: a step that polled
//! after it changed the planning repo leaves its poll to the pass its end wakes, so no pass decides
//! from an older one than its steps saw.
//!
//! Loom's own slicing merge is not a change by Jann (R-o): when the merge is recorded, the step
//! asks the poller which commits since the epic's intake changed its content
//! ([`Poller::content_changes`]) and marks the new content seen when only Loom's merges did.

mod git;
pub(crate) mod hash;
mod items;

use std::path::{Path, PathBuf};
use std::sync::{Arc, PoisonError};

use loom_plan::ReadError;
use loom_run::git::GitError;
use thiserror::Error;

use crate::git_auth::{AuthError, GitAuth};
use crate::git_locks::remove_stale_locks;
use tokio::sync::Mutex;

pub use items::{Planned, Skipped};

/// The directory of the poller's clone under the data directory.
#[must_use]
pub fn clone_path(data_dir: &Path) -> PathBuf {
    data_dir.join("planning")
}

/// What the poller needs to know.
#[derive(Debug, Clone)]
pub struct PollConfig {
    /// The project whose planning repo it is.
    pub project: String,
    /// The planning repo's remote (URL or path).
    pub remote: String,
    /// The branch of the planning repo.
    pub branch: String,
    /// The poller's clone, see [`clone_path`].
    pub clone: PathBuf,
}

/// A poll that did not complete.
#[derive(Debug, Error)]
pub enum PollError {
    /// A git command failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// The planning token's variable is not set; only its name is said.
    #[error("the token variable `{var}` is not set")]
    MissingToken {
        /// The variable's name.
        var: String,
    },
    /// The planning repo could not be read.
    #[error(transparent)]
    Read(#[from] ReadError),
    /// A file operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// The reading task did not finish.
    #[error("reading the planning repo failed: {0}")]
    Task(#[from] tokio::task::JoinError),
}

impl From<AuthError> for PollError {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::MissingToken { var } => Self::MissingToken { var },
            AuthError::Git(e) => Self::Git(e),
        }
    }
}

/// What one poll found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Poll {
    /// The commit of the planning repo it read.
    pub head: String,
    /// Its epics and stories.
    pub items: Vec<Planned>,
    /// The items that were left out, with their reasons.
    pub skipped: Vec<Skipped>,
}

/// The poller of one project's planning repo.
#[derive(Debug)]
pub struct Poller {
    config: PollConfig,
    auth: GitAuth,
    /// Held while the clone is fetched, reset and read. Whether the last poll left the clone whole:
    /// after a start or a failed poll a killed git may have left its locks there.
    lock: Mutex<bool>,
    /// What the last poll that completed found.
    latest: std::sync::Mutex<Option<Arc<Poll>>>,
}

impl Poller {
    /// A poller; the clone is made by the first poll.
    #[must_use]
    pub fn new(config: PollConfig) -> Self {
        Self {
            config,
            auth: GitAuth::ambient(),
            lock: Mutex::new(false),
            latest: std::sync::Mutex::default(),
        }
    }

    /// Signs in to the planning repo's remote with `auth` instead of the machine's own
    /// credentials.
    #[must_use]
    pub fn with_auth(mut self, auth: GitAuth) -> Self {
        self.auth = auth;
        self
    }

    /// What this poller was made with.
    #[must_use]
    pub fn config(&self) -> &PollConfig {
        &self.config
    }

    /// What the last poll that completed found; `None` before the first one.
    #[must_use]
    pub fn latest(&self) -> Option<Arc<Poll>> {
        self.latest
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Fetches the planning repo, resets the clone to the branch's head and reads it.
    ///
    /// Items that don't parse or that `loom plan check` reports errors on are in
    /// [`Poll::skipped`], each with a logged reason; the rest are in [`Poll::items`].
    ///
    /// # Errors
    /// [`PollError`] when git fails or the clone is no planning repo at all.
    pub async fn poll(&self) -> Result<Arc<Poll>, PollError> {
        let mut whole = self.lock.lock().await;
        if !*whole {
            remove_stale_locks(&self.config.clone).await?;
        }
        *whole = false;
        let PollConfig {
            project,
            remote,
            branch,
            clone,
        } = &self.config;
        // A clone made now is at the branch's head; one kept is fetched and reset to it.
        if !git::ensure_clone::<PollError>(&self.auth, remote, branch, clone).await? {
            git::fetch_and_reset(&self.auth, clone, remote, branch).await?;
        }
        let head = git::head(clone).await?;
        let (items, skipped) = {
            let (clone, project) = (clone.clone(), project.clone());
            tokio::task::spawn_blocking(move || {
                let repo = loom_plan::read(&clone)?;
                Ok::<_, PollError>(items::plan(&project, &clone, &repo))
            })
            .await??
        };
        for s in &skipped {
            tracing::warn!(key = ?s.key, path = %s.path, reason = %s.reason, "left out of the poll");
        }
        let poll = Arc::new(Poll {
            head,
            items,
            skipped,
        });
        // Under the clone's lock, so that a later poll is never replaced by an earlier one.
        *self.latest.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&poll));
        *whole = true;
        Ok(poll)
    }

    /// Whether `head` (a commit a poll read) holds `commit` in its history.
    ///
    /// # Errors
    /// None today; the signature leaves room for git failing in other ways than "no".
    pub async fn holds(&self, head: &str, commit: &str) -> Result<bool, PollError> {
        let _guard = self.lock.lock().await;
        Ok(git::holds(&self.config.clone, head, commit).await)
    }

    /// The commits that the merge `merge` of a pull request with the head `head` left on the
    /// branch, without `merge` itself, whichever way it was merged: the pull request's own for a
    /// merge commit, their copies for a rebase, none for a squash.
    ///
    /// # Errors
    /// [`PollError`] when git fails or the clone does not hold `merge`.
    pub async fn merged_commits(&self, merge: &str, head: &str) -> Result<Vec<String>, PollError> {
        let _guard = self.lock.lock().await;
        Ok(git::merged_commits(&self.auth, &self.config.clone, merge, head).await?)
    }

    /// The commits of `from..head` that changed the content of the epic in folder `scope` (R-q):
    /// its files and its set of stories, not the text of a story.
    ///
    /// # Errors
    /// [`PollError::Git`] when git fails (an unknown commit included).
    pub async fn content_changes(
        &self,
        from: &str,
        head: &str,
        scope: &str,
    ) -> Result<Vec<String>, PollError> {
        let _guard = self.lock.lock().await;
        Ok(git::content_changes(&self.config.clone, from, head, scope).await?)
    }
}
