//! The epic's seen content after Loom's own slicing merge (R-q, R-o).
//!
//! The merge brings the epic its stories, so its content hash changes; that is Loom's change, not
//! Jann's, and must not send the epic back to intake. Jann may also have changed the epic while it
//! was being sliced, and that must not be lost behind the merge. So when the merge is recorded, the
//! commits that touched the epic's folder since the content its intake judged are looked at: when
//! every content change among them is of a slicing merge Loom recorded (every commit the merge
//! brought, whichever way it was merged), the epic's current hash becomes its seen
//! one; otherwise the seen hash stays, the epic reads as changed, and it goes back to intake once
//! it is active.

use loom_core::state::ItemRef;

use super::{StepDeps, StepError};

/// The commits that the merge `merge` of a slicing pull request with the head `head` brought to the
/// planning repo's branch, without `merge` itself; none when the poll does not hold it yet.
///
/// # Errors
/// [`StepError`] when the planning repo cannot be polled or read.
pub(super) async fn brought_by(
    deps: &StepDeps,
    merge: &str,
    head: &str,
) -> Result<Vec<String>, StepError> {
    let poll = deps.poller.poll().await?;
    if !deps.poller.holds(&poll.head, merge).await? {
        return Ok(Vec::new());
    }
    Ok(deps.poller.merged_commits(merge, head).await?)
}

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
    let Some(intake) = judged_commit(deps, epic).await? else {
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

/// The planning repo's commit whose content the epic's last intake judged: the one its seen content
/// was recorded with. Not that of its last move to `intake`: an edit made while the epic is there is
/// judged again without another move.
async fn judged_commit(deps: &StepDeps, epic: &ItemRef) -> Result<Option<String>, StepError> {
    let stores = &deps.stores;
    let Some(seen) = stores.seen.get(&epic.project, &epic.key).await? else {
        return Ok(None);
    };
    let judged = stores
        .verdicts
        .intake(&epic.project, epic.kind, &epic.key, &seen)
        .await?;
    Ok(judged.and_then(|v| v.commit))
}
