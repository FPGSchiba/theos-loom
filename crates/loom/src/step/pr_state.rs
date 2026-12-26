//! `poll_pr` (R-p): reads a pull request's state from GitHub and records it; the reconciler moves
//! the item on what is recorded. A slicing pull request that Jann merged is recorded as a slicing
//! merge, so that its stories are not taken as a change by Jann (Ruling 11).

use loom_core::state::{ItemKind, ItemRef};
use loom_store::runs::PrState;

use super::merge_slicing;
use super::{StepDeps, StepError};

/// Reads pull request `number` of `item` and records its state.
///
/// # Errors
/// [`StepError`] when `gh` or a store fails; nothing is recorded then.
pub(super) async fn run(deps: &StepDeps, item: &ItemRef, number: u64) -> Result<(), StepError> {
    let repo = match item.kind {
        ItemKind::Epic => deps.planning_repo.clone(),
        ItemKind::Story => {
            let prs = deps
                .stores
                .runs
                .prs_of(&item.project, item.kind, &item.key)
                .await?;
            prs.into_iter()
                .find(|p| p.number == number)
                .map(|p| p.repo)
                .ok_or_else(|| StepError::NoPullRequest {
                    key: item.key.clone(),
                    branch: format!("#{number}"),
                })?
        }
    };
    let facts = deps.gh_for(&repo).view(&repo, number).await?;
    match facts.state.as_str() {
        "MERGED" if item.kind == ItemKind::Epic => merge_slicing::record(deps, item, number).await,
        "MERGED" => Ok(deps
            .stores
            .runs
            .pr_state(&repo, number, PrState::Merged)
            .await?),
        "CLOSED" => Ok(deps
            .stores
            .runs
            .pr_state(&repo, number, PrState::Closed)
            .await?),
        _ => Ok(deps
            .stores
            .runs
            .pr_state(&repo, number, PrState::Open)
            .await?),
    }
}
