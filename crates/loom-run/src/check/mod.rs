//! The end-of-run checks per role (spec §4.2 R-j, R-k, R-l, R-m, R-u).
//!
//! [`run`] checks what a worker left behind against its brief and returns the failures, each a
//! sentence naming the missing item. A failure is a finding about the work; a [`CheckError`] means
//! the check itself could not be made (a brief of the wrong role, a path outside the work tree, a
//! tool that did not run). One module per role; a new role is one module and one arm of [`run_view`].
//!
//! The checks read the run through a [`RepoView`] (decision 0058): [`CloneView`] inside the
//! container, `loom::verdict::CapturedView` on Loom's side. [`run`] and [`run_with`] are the
//! container's entry: they build the [`CloneView`].

mod clone_view;
mod gh;
mod git;
mod implementer;
mod refiner;
mod safe_path;
mod slicer;
mod view;

use std::path::Path;

use loom_core::kit::{Brief, Role};
use loom_plan::ReadError;
use thiserror::Error;

use crate::git::GitError;

pub(crate) use clone_view::not_clone_root;
pub use clone_view::{CloneView, PrLookup};
pub use gh::{PR_JSON_FIELDS, PrView, pr_view};
pub use safe_path::relative as validate_repo_path;
pub use slicer::output_dir;
pub(crate) use slicer::{NO_BASE, slicer_stories};
pub use view::{DEFAULT_MAX_DOCUMENT_BYTES, PlanTree, RepoView, Rev};

/// One thing the worker left undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// What is missing, in plain words.
    pub what: String,
}

impl Failure {
    pub(crate) fn new(what: impl Into<String>) -> Failure {
        Failure { what: what.into() }
    }
}

/// What a role check found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    /// Everything undone; the check passes when this is empty.
    pub failures: Vec<Failure>,
    /// Lines worth showing whether or not the check passes.
    pub notes: Vec<String>,
}

/// The check could not be made.
#[derive(Debug, Error)]
pub enum CheckError {
    /// The brief is for another role than the one being checked.
    #[error("the brief is for the {got} role, not {expected}")]
    RoleMismatch {
        /// The role being checked.
        expected: Role,
        /// The brief's role.
        got: Role,
    },
    /// The brief lacks a field its role needs.
    #[error("the brief has no `{field}`")]
    MissingField {
        /// The field's name.
        field: &'static str,
    },
    /// A path of the brief is absolute, climbs out with `..`, or resolves outside the work tree.
    #[error("`{path}` is outside the work tree")]
    OutsideWork {
        /// The path as the brief wrote it.
        path: String,
    },
    /// A file could not be read.
    #[error("{what}: {source}")]
    Io {
        /// What was being read.
        what: String,
        /// The cause.
        #[source]
        source: std::io::Error,
    },
    /// `git` ran and failed in a way that is not a finding.
    #[error("git: {0}")]
    Git(String),
    /// `gh` ran and failed in a way that is not a finding.
    #[error("gh: {0}")]
    Gh(String),
    /// `git` or `gh` did not run at all: it could not be started, or its token is not set.
    #[error("{0}")]
    NotRun(String),
    /// A document is bigger than the cap on documents (`[capture] max_document_bytes`).
    #[error("{path} is bigger than {cap} bytes, the cap on documents (max_document_bytes)")]
    DocumentTooBig {
        /// The document, repo-relative.
        path: String,
        /// The cap.
        cap: u64,
    },
    /// The run's data lists more than Loom handles (a tree that nests one subtree many times), or
    /// its listing ran past its time: the run fails its check with this, it is not an error.
    #[error("the run's data is too large to check: {0}")]
    TooLarge(String),
    /// A log of the kit (the dispatch log, the ask-decider log) could not be read.
    #[error("{name}: {reason}")]
    Log {
        /// The log's file name.
        name: String,
        /// Why not.
        reason: String,
    },
    /// The ask-decider log could not be read.
    #[error("ask-decider log: {0}")]
    DeciderLog(#[source] std::io::Error),
    /// A fact the view needs was never loaded into it: its builder did not ask for it (the pull
    /// request, the branch's tip on the remote, the planning tree).
    #[error("{0} was not loaded into the view")]
    NotLoaded(&'static str),
    /// The planning copy could not be read.
    #[error(transparent)]
    Plan(#[from] ReadError),
}

impl CheckError {
    /// Whether the check could not be made because of what the worker left (a document or log that
    /// does not read, a planning repo it broke, data over a cap): a finding about its work, where
    /// every other error is Loom's or the host's.
    #[must_use]
    pub fn is_the_workers(&self) -> bool {
        match self {
            Self::DocumentTooBig { .. }
            | Self::TooLarge(_)
            | Self::Log { .. }
            | Self::Plan(ReadError::NoLoomToml(_)) => true,
            Self::RoleMismatch { .. }
            | Self::MissingField { .. }
            | Self::OutsideWork { .. }
            | Self::Io { .. }
            | Self::Git(_)
            | Self::Gh(_)
            | Self::NotRun(_)
            | Self::DeciderLog(_)
            | Self::NotLoaded(_)
            | Self::Plan(ReadError::NotADirectory(_) | ReadError::Io { .. }) => false,
        }
    }
}

impl From<GitError> for CheckError {
    fn from(error: GitError) -> Self {
        match error {
            GitError::Failed { .. } | GitError::TimedOut { .. } => Self::Git(error.to_string()),
            GitError::Spawn { .. } | GitError::WorkerClone { .. } => {
                Self::NotRun(error.to_string())
            }
        }
    }
}

/// Checks the work of a worker of `role` in `work` against its `brief`, with git and files on the
/// clone ([`CloneView`]).
///
/// The implementer check asks `gh` for the pull request; see [`run_with`] to ask something else.
/// `answered` is the number of questions the decider answered, which the refiner check holds the
/// design's decisions section to; `None` counts them in the clone's ask-decider log. A slicer's
/// clone is its output folder, not `work`.
///
/// # Errors
///
/// [`CheckError`] when the brief is not for `role` or lacks a field, a path escapes `work`, or a
/// tool does not run.
pub fn run(
    role: Role,
    brief: &Brief,
    work: &Path,
    answered: Option<usize>,
) -> Result<Report, CheckError> {
    run_with(role, brief, work, answered, &pr_view)
}

/// [`run`] with the pull request lookup given: `pr` returns the pull request of the branch checked
/// out in the work tree, or `None` when it has none. It is the one seam in the checks: Rust's
/// `Command` finds only `gh.exe` on `PATH`, so a fake `gh` script cannot stand in on Windows.
///
/// # Errors
///
/// As [`run`].
pub fn run_with(
    role: Role,
    brief: &Brief,
    work: &Path,
    answered: Option<usize>,
    pr: PrLookup<'_>,
) -> Result<Report, CheckError> {
    if brief.role != role {
        return Err(CheckError::RoleMismatch {
            expected: role,
            got: brief.role,
        });
    }
    let dir = match role {
        Role::Slicer => slicer::output_dir(brief, work)?,
        Role::Refiner | Role::Implementer => work.to_path_buf(),
    };
    run_view(role, brief, &CloneView::new(dir).with_pr(pr), answered)
}

/// Checks the work of a worker of `role` as `view` shows it, against its `brief`. The one entry of
/// the checks: the container passes a [`CloneView`], Loom a `CapturedView`.
///
/// # Errors
///
/// [`CheckError`] when the brief is not for `role` or lacks a field, a path escapes the repository,
/// or the view cannot be read.
pub fn run_view(
    role: Role,
    brief: &Brief,
    view: &dyn RepoView,
    answered: Option<usize>,
) -> Result<Report, CheckError> {
    if brief.role != role {
        return Err(CheckError::RoleMismatch {
            expected: role,
            got: brief.role,
        });
    }
    match role {
        Role::Refiner => refiner::check(brief, view, answered),
        Role::Implementer => implementer::check(view),
        Role::Slicer => slicer::check(brief, view),
    }
}

/// What a document the checks read came to: its text, or the failure to report instead.
pub(crate) enum Document {
    /// The file is not there.
    Missing,
    /// The file is over the cap on documents.
    TooBig(String),
    /// The file's bytes.
    Bytes(Vec<u8>),
}

/// The file `path` at `rev`, with a missing file and one over the cap told apart from an error.
pub(crate) fn document(view: &dyn RepoView, rev: Rev, path: &str) -> Result<Document, CheckError> {
    match view.blob_at(rev, path) {
        Ok(Some(bytes)) => Ok(Document::Bytes(bytes)),
        Ok(None) => Ok(Document::Missing),
        Err(error @ CheckError::DocumentTooBig { .. }) => Ok(Document::TooBig(error.to_string())),
        Err(error) => Err(error),
    }
}
