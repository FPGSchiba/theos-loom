//! The ports of the rules to the outside world, and the facts they carry.
//!
//! The rules take these traits, never GitHub or the database: production wires the GitHub App
//! client and Loom's run records, tests wire the fakes of the `testing` module (feature `testing`).

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use loom_core::run::RunId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::repo::RepoId;

/// A boxed future, as `loom::state_sync` has it, so the ports stay object-safe.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A GitHub call that failed, or the GitHub App client that could not be made.
///
/// No variant ever holds the App's private key or any part of it: a key file that can't be used
/// is named by its path only.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum GithubError {
    /// The App's private key file can't be read, or is not a key.
    #[error("the GitHub App's key file {}: {reason}", path.display())]
    KeyFile {
        /// The path of the key file.
        path: PathBuf,
        /// Why it can't be used (never its content).
        reason: String,
    },
    /// An environment variable the App's configuration needs is missing or not valid.
    #[error("the environment variable {name}: {problem}")]
    Env {
        /// The variable.
        name: String,
        /// What is wrong with it.
        problem: String,
    },
    /// GitHub could not be reached, or answered in a form the client could not read.
    #[error("GitHub could not be reached or read: {message}")]
    Transport {
        /// What failed.
        message: String,
    },
    /// The Loom GitHub App is not installed on the repository.
    #[error("the Loom GitHub App is not installed on {repo}")]
    NotInstalled {
        /// The repository.
        repo: RepoId,
    },
    /// GitHub answered with an error.
    #[error("GitHub answered {status}: {message}")]
    Api {
        /// The HTTP status.
        status: u16,
        /// GitHub's message.
        message: String,
    },
    /// A fake that was told to fail, or that lacks what the test asked for.
    #[error("fake GitHub: {0}")]
    Fake(String),
}

/// A lookup in Loom's own records that failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PortError {
    /// The records could not be read.
    #[error("Loom's records are not available: {0}")]
    Unavailable(String),
    /// A fake that was told to fail.
    #[error("fake: {0}")]
    Fake(String),
}

/// A repository's merge settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoSettings {
    /// Squash merging is allowed.
    pub allow_squash_merge: bool,
    /// Merge commits are allowed.
    pub allow_merge_commit: bool,
    /// Rebase merging is allowed.
    pub allow_rebase_merge: bool,
}

/// A required status check of a branch protection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequiredCheck {
    /// The check's name.
    pub context: String,
    /// The GitHub App whose check run counts (the integration id), when pinned.
    pub app_id: Option<u64>,
}

/// The rules in force on the default branch: rulesets and classic protection, in one view.
#[expect(
    clippy::struct_excessive_bools,
    reason = "a flat mirror of GitHub's protection settings, one flag per setting R3 judges"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Protection {
    /// Any protection at all.
    pub exists: bool,
    /// The required status checks.
    pub required_checks: Vec<RequiredCheck>,
    /// Branches must be up to date before merging.
    pub strict: bool,
    /// Pull requests are required.
    pub pull_request_required: bool,
    /// Force pushes are blocked.
    pub force_push_blocked: bool,
    /// Deleting the branch is blocked.
    pub deletion_blocked: bool,
    /// Linear history is required.
    pub linear_history: bool,
    /// The merge methods a ruleset allows, when one restricts them.
    pub allowed_merge_methods: Option<Vec<String>>,
    /// Administrators or other actors can bypass the protection, or may: a ruleset whose bypass
    /// actors the App can't see counts as one that has some (the audit fails closed).
    pub bypass_possible: bool,
    /// The rulesets in force whose bypass actors the App can't see, by name (or id when it has
    /// none). GitHub shows a ruleset's bypass actors only to callers that may edit it. Each one
    /// makes `bypass_possible` true; audit R3 names them as its reason.
    #[serde(default)]
    pub bypass_unknown: Vec<String>,
}

/// A check run on a commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRunFact {
    /// The check's name.
    pub name: String,
    /// `queued`, `in_progress` or `completed`.
    pub status: String,
    /// The conclusion of a completed run: `success`, `failure`, ...
    pub conclusion: Option<String>,
    /// The GitHub App that posted it.
    pub app_id: Option<u64>,
    /// The run's page.
    pub url: String,
}

/// What the audit reads from GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubFacts {
    /// The repository's merge settings.
    pub settings: RepoSettings,
    /// The protection of the default branch.
    pub protection: Protection,
    /// The check runs on the commit that was asked for, oldest first (by id, which GitHub hands
    /// out rising; a run's start time is whatever its poster set), so the last run of a name is
    /// its latest (audit R11 relies on this order).
    #[serde(default)]
    pub check_runs: Vec<CheckRunFact>,
}

/// What the contract reads of a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PullRequestFacts {
    /// The number.
    pub number: u64,
    /// The title.
    pub title: String,
    /// The body.
    pub body: String,
    /// The base branch.
    pub base_ref: String,
    /// The base branch's head commit.
    pub base_sha: String,
    /// The pull request's head commit.
    pub head_sha: String,
}

/// The runs behind a pull request, as Loom's records have them. A story's PR holds the commits
/// of every run of that story (the refiner's, the implementer's, a retry's), so the record
/// lists them all (decision 0042).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRecord {
    /// The story's key, such as `ED-12`.
    pub story: String,
    /// The runs of that story that worked on the PR.
    pub runs: Vec<RunId>,
}

impl RunRecord {
    /// The runs, comma-separated, for reasons.
    #[must_use]
    pub fn runs_text(&self) -> String {
        let ids: Vec<String> = self.runs.iter().map(ToString::to_string).collect();
        ids.join(", ")
    }
}

/// A check run for Loom's App to post.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckRunPost {
    /// The check's name, such as `loom-contract`.
    pub name: String,
    /// The commit it is posted on.
    pub head_sha: String,
    /// Whether it concluded `success` (otherwise `failure`).
    pub success: bool,
    /// The run's title.
    pub title: String,
    /// The run's Markdown summary.
    pub summary: String,
}

/// Reads repository and pull request facts through the GitHub App.
pub trait GithubReader: Send + Sync {
    /// Settings, protection of `branch` and the check runs on `head_sha` of `repo`.
    fn repo_facts<'a>(
        &'a self,
        repo: &'a RepoId,
        branch: &'a str,
        head_sha: &'a str,
    ) -> BoxFuture<'a, Result<GithubFacts, GithubError>>;

    /// A pull request of `repo`.
    fn pull_request<'a>(
        &'a self,
        repo: &'a RepoId,
        number: u64,
    ) -> BoxFuture<'a, Result<PullRequestFacts, GithubError>>;
}

/// Posts a check run through the GitHub App.
pub trait CheckPoster: Send + Sync {
    /// Posts `check` on `repo`.
    fn post<'a>(
        &'a self,
        repo: &'a RepoId,
        check: &'a CheckRunPost,
    ) -> BoxFuture<'a, Result<(), GithubError>>;
}

/// Finds the run that opened a pull request.
pub trait RunLookup: Send + Sync {
    /// The run behind pull request `pr` of `repo`; `None` for Jann's own.
    fn run_for_pr<'a>(
        &'a self,
        repo: &'a RepoId,
        pr: u64,
    ) -> BoxFuture<'a, Result<Option<RunRecord>, PortError>>;
}

/// Tells whether Jann approved a pull request's current head in Loom.
pub trait ApprovalLookup: Send + Sync {
    /// Whether `head_sha` of pull request `pr` of `repo` is approved.
    fn approved<'a>(
        &'a self,
        repo: &'a RepoId,
        pr: u64,
        head_sha: &'a str,
    ) -> BoxFuture<'a, Result<bool, PortError>>;
}
