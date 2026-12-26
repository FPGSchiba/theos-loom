//! The story branch on the remote (R-f, R-g). Loom's runs of the story write it, one at a time, so
//! Loom may replace what they left there, always with `--force-with-lease`. A person may push there
//! too, before or during a run, and their work is never overwritten: Loom replaces the branch only
//! when every commit this would drop says that a run of the story made it (the `Loom-Run` trailer of
//! the clone's `commit-msg` hook). Where the branch was when a run began or ended proves nothing of
//! the kind, and neither does a run's captured history, which holds what the run started from or
//! pulled. A worker's commit without the trailer blocks the story like a person's: the safe side.

use loom_core::state::ItemRef;
use loom_store::runs::RunRow;

use super::repos::ComponentRepo;
use super::{StepDeps, StepError, block};
use crate::inspect::InspectError;

/// What Loom may replace on the story branch.
pub(super) enum Lease {
    /// The commit the branch is at; replacing it loses nobody's work. Empty when there is no branch.
    At(String),
    /// Nothing: the branch holds a commit no run of the story made. Why, in plain words.
    Foreign(String),
}

/// What Loom may replace on the branch of `row`, a run of `item`, when it sets it to `to`: a commit
/// of the remote or of Loom's inspection repository.
pub(super) async fn lease(
    deps: &StepDeps,
    item: &ItemRef,
    row: &RunRow,
    repo: &ComponentRepo,
    to: &str,
) -> Result<Lease, StepError> {
    let remote = &deps.component_remote;
    let Some(tip) = remote.tip(&repo.url, &row.branch).await? else {
        return Ok(Lease::At(String::new()));
    };
    if tip == to {
        return Ok(Lease::At(tip));
    }
    let inspection = deps.driver.inspection(&repo.slug).await?;
    remote
        .fetch_into(&inspection, &repo.url, &row.branch, to)
        .await?;
    // What the default branch has is not lost with the story branch: a run may have merged it.
    let main = remote.tip(&repo.url, &repo.default_branch).await?;
    if let Some(main) = &main {
        remote
            .fetch_into(&inspection, &repo.url, &repo.default_branch, main)
            .await?;
    }
    let kept: Vec<&str> = std::iter::once(to).chain(main.as_deref()).collect();
    let dropped = match inspection.dropped(&tip, &kept).await {
        Ok(dropped) => dropped,
        Err(InspectError::Refused(why)) => {
            return Ok(Lease::Foreign(format!(
                "Loom cannot tell what replacing the story branch `{}` at {tip} would drop: {why}",
                row.branch
            )));
        }
        Err(other) => return Err(other.into()),
    };
    let runs = deps.stores.runs.runs_of(&item.project, &item.key).await?;
    let made = |by: &String| runs.iter().any(|r| r.id.to_string() == *by);
    let foreign = dropped.iter().find(|c| !c.runs.iter().any(made));
    Ok(match foreign {
        None => Lease::At(tip),
        Some(commit) => Lease::Foreign(format!(
            "the story branch `{}` at {tip} holds {}, a commit no run of Loom made for this story; \
             Loom did not overwrite it",
            row.branch, commit.sha
        )),
    })
}

/// Sets the branch of `row`, a run of `item` that failed, back to `to`, unless it is there or does
/// not exist. `false` when the item was blocked instead.
pub(super) async fn reset(
    deps: &StepDeps,
    item: &ItemRef,
    row: &RunRow,
    repo: &ComponentRepo,
    to: &str,
) -> Result<bool, StepError> {
    let tip = match lease(deps, item, row, repo, to).await? {
        Lease::At(tip) if tip.is_empty() || tip == to => return Ok(true),
        Lease::At(tip) => tip,
        Lease::Foreign(why) => {
            block::block(deps, item, Some(row.id), &format!("{why} (run {})", row.id)).await?;
            return Ok(false);
        }
    };
    let remote = &deps.component_remote;
    let inspection = deps.driver.inspection(&repo.slug).await?;
    match remote
        .force_branch(&inspection, &repo.url, &row.branch, Some(to), &tip)
        .await
    {
        Ok(()) => Ok(true),
        Err(StepError::StaleBranch { branch, detail }) => {
            let note = format!(
                "the story branch `{branch}` moved while Loom reset it; Loom did not overwrite \
                 it (run {}): {detail}",
                row.id
            );
            block::block(deps, item, Some(row.id), &note).await?;
            Ok(false)
        }
        Err(other) => Err(other),
    }
}
