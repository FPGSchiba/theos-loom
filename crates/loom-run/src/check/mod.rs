//! The end-of-run checks per role (spec §4.2 R-j, R-k, R-l, R-m, R-u).
//!
//! [`run`] checks what a worker left behind against its brief and returns the failures, each a
//! sentence naming the missing item. A failure is a finding about the work; a [`CheckError`] means
//! the check itself could not be made (a brief of the wrong role, a path outside the work tree, a
//! tool that did not run). One module per role; a new role is one module and one arm of [`run_with`].

mod gh;
mod git;
mod implementer;
mod refiner;
mod safe_path;
mod slicer;

use std::path::Path;

use loom_core::kit::{Brief, Role};
use thiserror::Error;

pub use gh::{PR_JSON_FIELDS, PrView, pr_view};
pub(crate) use slicer::{new_paths, not_clone_root, output_dir, slicer_stories};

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
    /// `git` did not run or failed in a way that is not a finding.
    #[error("git: {0}")]
    Git(String),
    /// `gh` did not run or failed in a way that is not a finding.
    #[error("gh: {0}")]
    Gh(String),
    /// The dispatch log could not be read.
    #[error("dispatch log: {0}")]
    Dispatch(#[source] std::io::Error),
    /// The ask-decider log could not be read.
    #[error("ask-decider log: {0}")]
    DeciderLog(#[source] std::io::Error),
    /// The planning copy could not be read.
    #[error(transparent)]
    Plan(#[from] loom_plan::ReadError),
}

/// Checks the work of a worker of `role` in `work` against its `brief`.
///
/// The implementer check asks `gh` for the pull request; see [`run_with`] to ask something else.
/// `answered` is the number of questions the decider answered, which the refiner check holds the
/// design's decisions section to; `None` counts them in the clone's ask-decider log.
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
    pr: &dyn Fn(&Path) -> Result<Option<PrView>, CheckError>,
) -> Result<Report, CheckError> {
    if brief.role != role {
        return Err(CheckError::RoleMismatch {
            expected: role,
            got: brief.role,
        });
    }
    match role {
        Role::Refiner => refiner::check(brief, work, answered),
        Role::Implementer => implementer::check(work, pr),
        Role::Slicer => slicer::check(brief, work),
    }
}
