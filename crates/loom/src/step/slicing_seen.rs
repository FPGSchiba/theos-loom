//! The epic's seen content after Loom's own slicing merge (R-q, R-o).
//!
//! The merge brings the epic its stories, so its content hash changes; that is Loom's change, not
//! Jann's, and must not send the epic back to intake. Jann may also have changed the epic while it
//! was being sliced, and that must not be lost behind the merge. So when the merge is recorded, the
//! commits that touched the epic's folder since its intake are looked at: when every content
//! change among them is a slicing merge Loom recorded, the epic's current hash becomes its seen
//! one; otherwise the seen hash stays, the epic reads as changed, and it goes back to intake once
//! it is active.

use loom_core::state::{Cause, EpicStatus, ItemRef, ItemStatus};

use super::{StepDeps, StepError};

/// Marks the epic's current content as seen when Loom's slicing merge `merge` is the only change
/// to it since its intake. A merge the poll does not hold yet marks nothing (the epic then reads as
/// changed: a second intake, never a lost change).
///
/// # Errors
/// [`StepError`] when the planning repo or a store fails.
pub(super) async fn after_merge(
    deps: &StepDeps,
    epic: &ItemRef,
    merge: &str,
) -> Result<(), StepError> {
    let poll = deps.poller.poll().await?;
    let Some(planned) = poll
        .items
        .iter()
        .find(|p| p.item.kind == epic.kind && p.item.key == epic.key)
    else {
        return Ok(());
    };
    if !deps.poller.holds(&poll.head, merge).await? {
        tracing::warn!(epic = %epic.key, merge, "the planning repo does not hold the slicing merge yet");
        return Ok(());
    }
    let Some(intake) = intake_commit(deps, epic).await? else {
        tracing::warn!(epic = %epic.key, "the epic's intake names no commit; its content stays unseen");
        return Ok(());
    };
    let own = deps
        .stores
        .verdicts
        .slicing_merges(&deps.planning_repo)
        .await?;
    let changes = deps
        .poller
        .content_changes(&intake, &poll.head, &planned.scope)
        .await?;
    let janns: Vec<&String> = changes.iter().filter(|c| !own.contains(c)).collect();
    if janns.is_empty() {
        deps.stores
            .seen
            .set(&epic.project, &epic.key, &planned.hash)
            .await?;
    } else {
        tracing::info!(epic = %epic.key, commits = ?janns, "the epic changed during its slicing; it goes back to intake");
    }
    Ok(())
}

/// The planning repo's head when the epic last moved to `intake`.
async fn intake_commit(deps: &StepDeps, epic: &ItemRef) -> Result<Option<String>, StepError> {
    let events = deps
        .stores
        .state
        .events(&epic.project, epic.kind, &epic.key)
        .await?;
    Ok(events
        .iter()
        .rev()
        .find(|e| e.to == ItemStatus::Epic(EpicStatus::Intake))
        .and_then(|e| match &e.cause {
            Cause::EpicSeen { commit } | Cause::EpicChanged { commit } => commit.clone(),
            _ => None,
        }))
}
