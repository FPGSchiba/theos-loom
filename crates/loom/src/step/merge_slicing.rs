//! `merge_slicing` (R-o): merges the approved slicing pull request (`slicing = auto`) and records
//! its commits as Loom's own, so the poller does not take the stories it brings as a change by
//! Jann. One that does not fit what the planning repo has now is returned instead (`slicing_fits`).

use loom_core::decider::SlicingVerdict;
use loom_core::state::ItemRef;
use loom_store::runs::PrState;

use super::{StepDeps, StepError, return_slicing, slicing_fits, slicing_seen};

/// Squash-merges slicing pull request `number` and records the merge. The head commit is recorded
/// before the merge, the merge commit after it.
///
/// # Errors
/// [`StepError`] when `gh` or a store fails; a merge that did happen but was not recorded is
/// recorded by the next try, which sees the pull request merged and does not merge again.
pub(super) async fn run(deps: &StepDeps, epic: &ItemRef, number: u64) -> Result<(), StepError> {
    let repo = &deps.planning_repo;
    let facts = deps.gh_for(repo).view(repo, number).await?;
    match facts.state.as_str() {
        "MERGED" => {}
        // Jann closed it: nothing to merge; the reconciler slices again.
        "CLOSED" => {
            return Ok(deps
                .stores
                .runs
                .pr_state(repo, number, PrState::Closed)
                .await?);
        }
        _ => {
            let pr = deps
                .stores
                .runs
                .pr_for(repo, number)
                .await?
                .ok_or_else(|| StepError::NoPullRequest {
                    key: epic.key.clone(),
                    branch: format!("#{number}"),
                })?;
            if let Some(why) = slicing_fits::clash(deps, &pr, &facts.head).await? {
                tracing::info!(epic = %epic.key, pr = number, %why, "the slicing does not fit any more; it is returned");
                return return_slicing::run(deps, epic, number, vec![why]).await;
            }
            // The head is Loom's own before the merge lands, so that the poller never sees the new
            // stories as a change by Jann; the merge commit follows once GitHub names it.
            let verdicts = &deps.stores.verdicts;
            verdicts
                .record_slicing_merge(repo, number, &facts.head)
                .await?;
            deps.gh_for(repo)
                .merge_squash(repo, number, &facts.head)
                .await?;
        }
    }
    record(deps, epic, number).await
}

/// Records that slicing pull request `number` of `epic` is merged: its head, every commit its merge
/// brought to the branch and its merge commit as slicing merges (Ruling 11), the epic's new content as seen when only the merge changed
/// it (`slicing_seen`), then its state. A pull request nobody reviewed counts as approved by
/// whoever merged it.
///
/// # Errors
/// [`StepError::NotMerged`] when GitHub names no merge commit; other [`StepError`]s from `gh` and
/// the stores.
pub(super) async fn record(deps: &StepDeps, epic: &ItemRef, number: u64) -> Result<(), StepError> {
    let repo = &deps.planning_repo;
    let facts = deps.gh_for(repo).view(repo, number).await?;
    let commit = deps
        .gh_for(repo)
        .merge_commit(repo, number)
        .await?
        .ok_or_else(|| StepError::NotMerged {
            repo: repo.clone(),
            number,
        })?;
    let verdicts = &deps.stores.verdicts;
    if verdicts.slicing(repo, number).await?.is_none() {
        verdicts
            .record_slicing(repo, number, &SlicingVerdict::Approved)
            .await?;
    }
    // The head first and the merge commit last, as `StoredSlicing::merge_commit` reads them.
    verdicts
        .record_slicing_merge(repo, number, &facts.head)
        .await?;
    // A merge commit or a rebase leaves the pull request's commits on the branch one by one.
    for own in slicing_seen::brought_by(deps, &commit, &facts.head).await? {
        verdicts.record_slicing_merge(repo, number, &own).await?;
    }
    verdicts.record_slicing_merge(repo, number, &commit).await?;
    // Before the state: the merged state is what moves the epic on, and it must find the content
    // seen by then.
    slicing_seen::after_merge(deps, epic, &commit).await?;
    deps.stores
        .runs
        .pr_state(repo, number, PrState::Merged)
        .await?;
    Ok(())
}
