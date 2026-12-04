//! What the decider is told besides the call itself.

use std::path::PathBuf;

use crate::kit::Brief;
use crate::run::RunId;
use crate::state::ItemRef;

/// Where a decider call comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeciderContext {
    /// The project.
    pub project: String,
    /// The epic or story the call is about.
    pub item: ItemRef,
    /// The run that made the call; `None` for calls that come from no run.
    pub run: Option<RunId>,
    /// The run's clone on the host, when the decider may read it.
    pub work: Option<PathBuf>,
    /// The run's brief (its story, design and plan paths); `None` for calls outside a run, such
    /// as intakes and slicing reviews.
    pub brief: Option<Brief>,
}

/// A slicing pull request to review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlicingPr {
    /// The repository, `owner/name`.
    pub repo: String,
    /// The pull request's number.
    pub number: u64,
    /// The epic that was sliced.
    pub epic: ItemRef,
    /// Whether the plan check found nothing to report.
    pub plan_check_clean: bool,
}
