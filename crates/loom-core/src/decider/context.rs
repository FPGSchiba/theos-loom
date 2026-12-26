//! What the decider is told besides the call itself.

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
    /// The run's brief (its story, design and plan paths); `None` for calls outside a run, such
    /// as intakes and slicing reviews.
    pub brief: Option<Brief>,
}

/// What an approval call carries besides the ask: the document, as bytes the shim sent and Loom
/// hashed, and the builder-check answer. A decider judges exactly these bytes; it is never given
/// a path to a worker's clone (decision 0058).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApprovalCall<'a> {
    /// The bytes of the document the worker asked to have approved.
    pub document: &'a [u8],
    /// The latest builder-check answer from the worker's dispatch log: the worker's claim.
    pub builder_check: Option<&'a str>,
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
