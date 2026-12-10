//! `changed` and `intake`: what Jann changed since Loom last looked (R-q) and what the decider
//! said of the content as it is now.

use loom_core::decider::IntakeVerdict;
use loom_core::state::{EpicStatus, ItemKind, ItemStatus};

use super::subjects::Subject;
use super::{Cx, FactsError};

/// Whether the item's content differs from the last one seen. A new item has none seen, so it
/// counts as changed. Loom's own slicing merge does not count (R-o): an epic whose folder was
/// last touched by a commit that Loom recorded as its slicing merge is not changed.
pub(super) async fn changed(cx: &Cx<'_>, subject: &Subject<'_>) -> Result<bool, FactsError> {
    let Some(planned) = subject.planned else {
        return Ok(false);
    };
    let seen = cx
        .stores
        .seen
        .get(&subject.item.project, &subject.item.key)
        .await?;
    if seen.as_deref() == Some(planned.hash.as_str()) {
        return Ok(false);
    }
    let own_merge = subject.item.kind == ItemKind::Epic
        && planned
            .last_commit
            .as_ref()
            .is_some_and(|c| cx.own_merges.contains(c));
    Ok(!own_merge)
}

/// The decider's intake verdict on the item's current content, when it has one that counts:
/// an epic's verdict must be younger than its last move to `intake`; a story's counts only
/// while it has no state (a backlog story before intake queues it).
pub(super) async fn intake(
    cx: &Cx<'_>,
    subject: &Subject<'_>,
    status: Option<ItemStatus>,
) -> Result<Option<IntakeVerdict>, FactsError> {
    let (Some(planned), item) = (subject.planned, &subject.item) else {
        return Ok(None);
    };
    if item.kind == ItemKind::Story && status.is_some() {
        return Ok(None);
    }
    let stored = cx
        .stores
        .verdicts
        .intake(&item.project, item.kind, &item.key, &planned.hash)
        .await?;
    let Some(stored) = stored else {
        return Ok(None);
    };
    if item.kind == ItemKind::Epic && status.is_some() {
        let events = cx
            .stores
            .state
            .events(&item.project, item.kind, &item.key)
            .await?;
        let moved = events
            .iter()
            .rev()
            .find(|e| e.to == ItemStatus::Epic(EpicStatus::Intake))
            .map(|e| e.at);
        if moved.is_some_and(|at| stored.at < at) {
            return Ok(None);
        }
    }
    Ok(Some(stored.verdict))
}
