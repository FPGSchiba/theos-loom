//! What can stop a step. A step that returns an error has moved nothing that the next pass cannot
//! find again, and has counted no run (plan Review Focus 5). Where the fault is, [`super::fault`] tells.

use loom_core::decider::DeciderError;
use loom_run::git::GitError;
use loom_store::StoreError;
use thiserror::Error;

use crate::driver::DriverError;
use crate::github::GithubError;
use crate::inspect::InspectError;
use crate::poll::{PlanningError, PollError};

/// A step could not be done.
#[derive(Debug, Error)]
pub enum StepError {
    /// A store failed, or refused a move.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// `gh` failed.
    #[error(transparent)]
    Github(#[from] GithubError),
    /// A git command failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// Loom's inspection repository could not be used, or refused what a run would push
    /// ([`InspectError::Refused`], which a step turns into a block).
    #[error(transparent)]
    Inspect(#[from] InspectError),
    /// The run could not be made or finished.
    #[error(transparent)]
    Driver(#[from] DriverError),
    /// The decider could not decide.
    #[error(transparent)]
    Decider(#[from] DeciderError),
    /// The planning repo could not be polled.
    #[error(transparent)]
    Poll(#[from] PollError),
    /// Loom's clone of the planning repo could not be read.
    #[error("Loom's clone of the planning repo: {0}")]
    Clone(#[from] PlanningError),
    /// The planning repo's content is not what the step needs.
    #[error("planning repo: {0}")]
    Plan(String),
    /// A repository URL that git would read as an option.
    #[error("invalid repository url {0:?}")]
    BadUrl(String),
    /// A file operation failed.
    #[error("{what}: {source}")]
    Io {
        /// What was being done.
        what: &'static str,
        /// The operating system's error.
        #[source]
        source: std::io::Error,
    },
    /// The token variable of a remote is not set.
    #[error("the token variable `{var}` is not set")]
    MissingToken {
        /// The variable's name.
        var: String,
    },
    /// The item is not in the planning repo any more.
    #[error("`{key}` is not in the planning repo")]
    ItemGone {
        /// The item's key.
        key: String,
    },
    /// The component is not in the planning repo, or its settings are unusable.
    #[error("component `{component}`: {reason}")]
    Component {
        /// The component.
        component: String,
        /// What is wrong.
        reason: String,
    },
    /// The run has no record (or none that fits the step).
    #[error("run {run}: {reason}")]
    Run {
        /// The run.
        run: loom_core::run::RunId,
        /// What is wrong.
        reason: String,
    },
    /// The step's item has no pull request where the run's verdict said it has one.
    #[error("`{key}` has no pull request on `{branch}`")]
    NoPullRequest {
        /// The item's key.
        key: String,
        /// The branch.
        branch: String,
    },
    /// A pull request that should be merged has no merge commit.
    #[error("pull request {repo}#{number} has no merge commit")]
    NotMerged {
        /// The repository.
        repo: String,
        /// The pull request.
        number: u64,
    },
    /// A remote branch is not where Loom last saw it: `--force-with-lease` refused to overwrite it.
    #[error("the branch `{branch}` is not where Loom last saw it: {detail}")]
    StaleBranch {
        /// The branch.
        branch: String,
        /// What git said, without any token.
        detail: String,
    },
}

impl StepError {
    /// A file error with what was being done.
    pub(crate) fn io(what: &'static str) -> impl FnOnce(std::io::Error) -> Self {
        move |source| Self::Io { what, source }
    }
}
