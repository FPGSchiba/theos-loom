//! `intake`: the decider's verdict on a new or changed epic, or on a backlog story (R-q, R-w).
//!
//! The step writes the verdict under the content hash it judged and marks that content as seen;
//! the reconciler reads both in its next pass and moves the item (`intake` for an epic is itself
//! the first move here).

use loom_core::decider::{DeciderContext, IntakeVerdict};
use loom_core::state::{Cause, EpicState, ItemRef, Target};

use super::{StepDeps, StepError, transition};

/// The decider's context for an item, without a run.
fn context(deps: &StepDeps, item: &ItemRef) -> DeciderContext {
    DeciderContext {
        project: deps.project.clone(),
        item: item.clone(),
        run: None,
        brief: None,
    }
}

/// The planning repo's head and the content hash of `item` as it is there now.
async fn content(deps: &StepDeps, item: &ItemRef) -> Result<(String, String), StepError> {
    let poll = deps.poller.poll().await?;
    let planned = poll
        .items
        .iter()
        .find(|p| p.item.kind == item.kind && p.item.key == item.key)
        .ok_or_else(|| StepError::ItemGone {
            key: item.key.clone(),
        })?;
    Ok((poll.head.clone(), planned.hash.clone()))
}

/// Stores the verdict on the content `hash`, read at the commit `head`, and marks the content as
/// seen.
async fn record(
    deps: &StepDeps,
    item: &ItemRef,
    head: &str,
    hash: &str,
    verdict: &IntakeVerdict,
) -> Result<(), StepError> {
    deps.stores
        .verdicts
        .record_intake(&item.project, item.kind, &item.key, hash, head, verdict)
        .await?;
    deps.stores.seen.set(&item.project, &item.key, hash).await?;
    Ok(())
}

/// Takes in an epic: moves it to `intake` unless it is there, asks the decider, records the
/// verdict. The move comes first, so the verdict is younger than it (the facts ignore an older
/// one).
///
/// # Errors
/// [`StepError`] when the planning repo, the decider or a store fails; nothing is recorded then.
pub(super) async fn epic(deps: &StepDeps, epic: &ItemRef) -> Result<(), StepError> {
    let (head, hash) = content(deps, epic).await?;
    let seen = deps
        .stores
        .state
        .current(&epic.project, epic.kind, &epic.key)
        .await?;
    let commit = Some(head.clone());
    let cause = if seen.is_some() {
        Cause::EpicChanged { commit }
    } else {
        Cause::EpicSeen { commit }
    };
    transition::apply(deps, epic, Target::Epic(EpicState::Intake), cause).await?;
    let verdict = deps.decider.intake_epic(epic, &context(deps, epic)).await?;
    record(deps, epic, &head, &hash, &verdict).await
}

/// Takes in a backlog story: asks the decider and records the verdict; the story has no state
/// before the reconciler queues it.
///
/// # Errors
/// [`StepError`] when the planning repo, the decider or a store fails; nothing is recorded then.
pub(super) async fn story(deps: &StepDeps, story: &ItemRef) -> Result<(), StepError> {
    let (head, hash) = content(deps, story).await?;
    let verdict = deps
        .decider
        .intake_story(story, &context(deps, story))
        .await?;
    record(deps, story, &head, &hash, &verdict).await
}
