//! `finish` of an implementer (R-n): records the pull request the verdict found, appends the
//! "Loom" section to its body, and moves the story to `in-review`. Jann may have merged or closed it
//! since the verdict: that is recorded like an open one, and `poll_pr` reads what became of it.

use loom_core::state::{Cause, ItemRef, StoryState, Target};
use loom_store::runs::RunRow;

use super::{StepDeps, StepError, loom_section, pr_body, transition};
use crate::driver::RunPlan;

/// Completes the implementer's pull request and moves the story.
pub(super) async fn run(
    deps: &StepDeps,
    item: &ItemRef,
    row: &RunRow,
    plan: &RunPlan,
) -> Result<(), StepError> {
    let repo = deps.repos.find(&item.component).await?;
    let pr = deps
        .gh_for(&repo.slug)
        .find(&repo.slug, &row.branch)
        .await?
        .ok_or_else(|| StepError::NoPullRequest {
            key: item.key.clone(),
            branch: row.branch.clone(),
        })?;
    let runs = &deps.stores.runs;
    if runs.pr_for(&repo.slug, pr.number).await?.is_none() {
        runs.pr(&repo.slug, pr.number, item, row.id).await?;
    }
    let section = loom_section::build(deps, item, row, plan).await?;
    let body = pr_body::complete(&pr.body, row.id, &section);
    if body != pr.body {
        deps.gh_for(&repo.slug)
            .edit_body(&repo.slug, pr.number, &body)
            .await?;
    }
    let to = Target::Story(StoryState::InReview);
    transition::apply(deps, item, to, Cause::PrOpened { pr: pr.number }).await?;
    Ok(deps.driver.discard(row.id, plan).await?)
}
