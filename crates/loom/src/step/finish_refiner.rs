//! `finish` of a refiner (R-g): pushes the story branch from the run's refs in Loom's inspection
//! repository, then moves the story to `refined`. An escalated refiner's checkpoint is pushed too,
//! and the story moves to `blocked` with the escalation as its cause (R-e), in this same step.
//!
//! The push carries only the refiner's design and plan, on top of the run's base (H4): anything
//! else blocks the story with the paths named. A refiner has the credentials to push, so the branch
//! may already hold what it pushed itself, on another line than its checked head: Loom replaces that
//! under a lease, and blocks the story over a commit no run made (`story_branch`). A capture that the
//! disk lost interrupts the run instead (R-e); an escalated one blocks the story, its checkpoint lost.

use loom_core::state::{Cause, ItemRef, StoryState, Target};
use loom_store::runs::RunRow;

use super::story_branch::{self, Lease};
use super::{StepDeps, StepError, block, transition};
use crate::driver::RunPlan;
use crate::inspect::{InspectError, PushLimits, PushPaths, head_ref};

/// Pushes the refiner's work and moves the story.
pub(super) async fn run(
    deps: &StepDeps,
    item: &ItemRef,
    row: &RunRow,
    plan: &RunPlan,
    escalated: bool,
) -> Result<(), StepError> {
    let Some(captured) = deps.driver.captured(row, plan).await? else {
        return lost(deps, item, row, plan, escalated).await;
    };
    let repo = deps.repos.find(&item.component).await?;
    let lease = match story_branch::lease(deps, item, row, &repo, &captured.refs().head).await? {
        Lease::At(tip) => tip,
        Lease::Foreign(why) => return refuse(deps, item, row, plan, escalated, &why).await,
    };
    let brief = &row.inputs.brief;
    let files: Vec<&str> = [&brief.design_path, &brief.plan_path]
        .into_iter()
        .filter_map(|p| p.as_deref())
        .collect();
    let limits = PushLimits {
        base: &row.base_commit,
        paths: PushPaths::Files(files),
    };
    let pushed = deps
        .component_remote
        .push(
            captured.repo(),
            &repo.url,
            &head_ref(row.id),
            &row.branch,
            &limits,
            Some(&lease),
        )
        .await;
    match pushed {
        Ok(_) => {}
        Err(StepError::Inspect(InspectError::Refused(why))) => {
            return refuse(deps, item, row, plan, escalated, &why).await;
        }
        Err(other) => return Err(other),
    }
    if escalated {
        block::block(deps, item, Some(row.id), &escalated_note(row)).await?;
    } else {
        let to = Target::Story(StoryState::Refined);
        transition::apply(deps, item, to, Cause::RunSucceeded { run: row.id }).await?;
    }
    Ok(deps.driver.discard(row.id, plan).await?)
}

/// Blocks the story because the run's work is not pushed, and drops its capture.
async fn refuse(
    deps: &StepDeps,
    item: &ItemRef,
    row: &RunRow,
    plan: &RunPlan,
    escalated: bool,
    why: &str,
) -> Result<(), StepError> {
    let refused = format!("Loom did not push run {}: {why}", row.id);
    let note = if escalated {
        format!("{}; {refused}", escalated_note(row))
    } else {
        refused
    };
    block::block(deps, item, Some(row.id), &note).await?;
    Ok(deps.driver.discard(row.id, plan).await?)
}

/// The run has no capture: the disk lost it, or an escalated run's clone could not be captured. A
/// passed run had one, as it was judged on it.
async fn lost(
    deps: &StepDeps,
    item: &ItemRef,
    row: &RunRow,
    plan: &RunPlan,
    escalated: bool,
) -> Result<(), StepError> {
    if !escalated {
        // Loom's own interruption, not the story's failure (R-e): the run stops counting and the
        // step starts again.
        tracing::warn!(run = %row.id, "the refiner's capture is gone; the run is interrupted");
        deps.stores.runs.interrupt(row.id).await?;
        return Ok(deps.driver.discard(row.id, plan).await?);
    }
    // The escalation blocks the story either way (R-e); there is nothing to push.
    let why = if row.head_commit.is_none() {
        "its capture failed, so its checkpoint was lost"
    } else {
        "its checkpoint was lost"
    };
    tracing::warn!(run = %row.id, "the escalated refiner has no capture: {why}");
    let note = format!("{}; {why}", escalated_note(row));
    block::block(deps, item, Some(row.id), &note).await?;
    Ok(deps.driver.discard(row.id, plan).await?)
}

/// The cause's note of a story whose refiner escalated.
fn escalated_note(row: &RunRow) -> String {
    format!("the refiner escalated in run {}", row.id)
}
