//! `finish` of a refiner (R-g): pushes the story branch from the run's clone, then moves the story
//! to `refined`. An escalated refiner's checkpoint is pushed too, and the story stays where it is
//! (a `block` step follows).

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
        // Loom restarted between the run and this step, and the clone went with the restart.
        if escalated {
            tracing::warn!(run = %row.id, "the escalated refiner's clone is gone; its checkpoint is lost");
            return Ok(());
        }
        let note = format!(
            "the refiner's work (run {}) was not pushed before its clone was lost; run it again",
            row.id
        );
        return block::block(deps, item, Some(row.id), &note).await;
    }
    let head = row.head_commit.as_deref().ok_or_else(|| StepError::Run {
        run: row.id,
        reason: "it has no head commit".to_owned(),
    })?;
    deps.component_remote
        .push(&work, &format!("{head}:refs/heads/{}", row.branch))
        .await?;
    if !escalated {
        let to = Target::Story(StoryState::Refined);
        transition::apply(deps, item, to, Cause::RunSucceeded { run: row.id }).await?;
    }
    deps.driver.discard(row.id);
    Ok(())
}
