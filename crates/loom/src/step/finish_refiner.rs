//! `finish` of a refiner (R-g): pushes the story branch from the run's clone, then moves the story
//! to `refined`. An escalated refiner's checkpoint is pushed too, and the story moves to `blocked`
//! with the escalation as its cause (R-e), in this same step. A clone lost in a restart interrupts
//! the run instead (R-e); an escalated one blocks the story, its checkpoint lost.

use loom_core::state::{Cause, ItemRef, StoryState, Target};
use loom_store::runs::RunRow;

use super::{StepDeps, StepError, block, transition};

/// Pushes the refiner's work and moves the story.
pub(super) async fn run(
    deps: &StepDeps,
    item: &ItemRef,
    row: &RunRow,
    escalated: bool,
) -> Result<(), StepError> {
    let work = deps.driver.work_dir(row.id);
    if !work.is_dir() {
        // Loom restarted between the run and this step, and the clone went with the restart. That
        // is Loom's own interruption, not the story's failure (R-e): the run stops counting and
        // the step starts again.
        if escalated {
            tracing::warn!(run = %row.id, "the escalated refiner's clone is gone; its checkpoint is lost");
            let note = format!(
                "{}; its checkpoint was lost in a restart",
                escalated_note(row)
            );
            block::block(deps, item, Some(row.id), &note).await?;
        } else {
            tracing::warn!(run = %row.id, "the refiner's clone is gone; the run is interrupted");
            deps.stores.runs.interrupt(row.id).await?;
        }
        return Ok(());
    }
    if escalated && row.head_commit.is_none() {
        // The escalation blocks the story either way (R-e); the checkpoint was never captured
        // (ruling C-6: the run's capture failed, its verdict says why), so there is nothing to
        // push.
        tracing::warn!(run = %row.id, "the escalated refiner was not captured; its checkpoint is lost");
        let note = format!(
            "{}; its capture failed, so its checkpoint was lost",
            escalated_note(row)
        );
        block::block(deps, item, Some(row.id), &note).await?;
        deps.driver.discard(row.id).await;
        return Ok(());
    }
    let head = row.head_commit.as_deref().ok_or_else(|| StepError::Run {
        run: row.id,
        reason: "it has no head commit".to_owned(),
    })?;
    let repo = deps.repos.find(&item.component).await?;
    deps.component_remote
        .push(&work, &repo.url, head, &row.branch)
        .await?;
    if escalated {
        block::block(deps, item, Some(row.id), &escalated_note(row)).await?;
    } else {
        let to = Target::Story(StoryState::Refined);
        transition::apply(deps, item, to, Cause::RunSucceeded { run: row.id }).await?;
    }
    deps.driver.discard(row.id).await;
    Ok(())
}

/// The cause's note of a story whose refiner escalated.
fn escalated_note(row: &RunRow) -> String {
    format!("the refiner escalated in run {}", row.id)
}
