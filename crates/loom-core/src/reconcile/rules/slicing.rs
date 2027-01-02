//! At most one slicing at a time in a project's planning repo (R-o).
//!
//! A slicer numbers its stories from the planning repo as it was when its run began. A second
//! slicing from the same tree would hand out the same keys, and the poller leaves out every story
//! whose key another one carries. So a slicing is out from its slicer's start until its pull
//! request is merged or closed, whatever became of its epic meanwhile, and no other slicer starts
//! until then.

use crate::kit::Role;
use crate::reconcile::facts::{ItemFacts, PrState, RunOutcome};
use crate::state::{EpicStatus, ItemKind, ItemRef, ItemStatus};

/// An epic that would be sliced now, and the slicing it waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// The epic that waits.
    pub epic: ItemRef,
    /// The slicing that is out.
    pub holder: SlicingHolder,
}

/// A slicing that is out: no other may start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlicingHolder {
    /// The key of its epic.
    pub epic: String,
    /// Its open pull request, when it has one yet.
    pub pr: Option<u64>,
}

/// The slicing of another epic than `epic` that is out, when there is one.
pub(super) fn holder(items: &[&ItemFacts], epic: &ItemRef) -> Option<SlicingHolder> {
    items
        .iter()
        .filter(|e| e.item.kind == ItemKind::Epic && e.item != *epic)
        .find_map(|e| is_out(e))
}

/// The slicing of `e` that is out: its open pull request, its running slicer, a slicer that is about
/// to be recorded, or one that ended and is not judged or has no pull request yet.
fn is_out(e: &ItemFacts) -> Option<SlicingHolder> {
    let holds = |pr| {
        Some(SlicingHolder {
            epic: e.item.key.clone(),
            pr,
        })
    };
    if let Some(pr) = e.pr.as_ref().filter(|pr| pr.state == PrState::Open) {
        return holds(Some(pr.number));
    }
    let last = e.runs.iter().rev().find(|r| r.role == Role::Slicer);
    if last.is_some_and(|r| r.outcome == RunOutcome::Running) {
        return holds(None);
    }
    // Only an epic in `slicing` goes on: a blocked one's passed slicer was refused.
    if e.status != Some(ItemStatus::Epic(EpicStatus::Slicing)) {
        return None;
    }
    let to_finish = last.is_some_and(|r| match r.outcome {
        RunOutcome::Unsettled => true,
        RunOutcome::Passed => e.pr.as_ref().is_none_or(|pr| pr.run != r.id),
        RunOutcome::Running
        | RunOutcome::Failed { .. }
        | RunOutcome::Escalated
        | RunOutcome::NotCounted { .. } => false,
    });
    if e.in_flight || to_finish {
        holds(None)
    } else {
        None
    }
}
