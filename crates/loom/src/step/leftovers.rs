//! What an earlier attempt or slicing left on the remotes, removed before a new run starts: an open
//! pull request and, for a slicing, its branch.

use loom_core::run::RunId;
use loom_core::state::ItemRef;
use loom_store::runs::PrState;

use super::{StepDeps, StepError, block, merge_slicing};

/// Closes the open pull request of `branch` in `repo` with a comment naming `run`, the run it
/// follows, when there is one.
pub(super) async fn close_open_pr(
    deps: &StepDeps,
    repo: &str,
    branch: &str,
    run: Option<RunId>,
) -> Result<(), StepError> {
    let Some(pr) = deps
        .gh_for(repo)
        .find(repo, branch)
        .await?
        .filter(|pr| pr.state == "OPEN")
    else {
        return Ok(());
    };
    let what = run.map_or_else(|| "this attempt".to_owned(), |run| format!("run {run}"));
    let comment = format!(
        "Closed by Loom: {what} did not lead to a merge. The next attempt starts again from a \
         clean branch."
    );
    deps.gh_for(repo).close(repo, pr.number, &comment).await?;
    if deps.stores.runs.pr_for(repo, pr.number).await?.is_some() {
        deps.stores
            .runs
            .pr_state(repo, pr.number, PrState::Closed)
            .await?;
    }
    Ok(())
}

/// Whether a slicing pull request of `epic` that was open when Loom last looked is merged by now; it
/// is recorded then.
async fn merged_since(deps: &StepDeps, epic: &ItemRef) -> Result<bool, StepError> {
    let runs = &deps.stores.runs;
    for pr in runs.prs_of(&epic.project, epic.kind, &epic.key).await? {
        if pr.state == PrState::Open
            && deps.gh_for(&pr.repo).view(&pr.repo, pr.number).await?.state == "MERGED"
        {
            merge_slicing::record(deps, epic, pr.number).await?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// Closes the slicing pull request that is still open on `branch` and deletes the branch, so that
/// the slicer about to start works from the planning repo's branch, whatever the slicing before it
/// left there. `false` when the slicer must not start: the item was blocked instead, or Jann merged
/// the slicing before, which is recorded, and the epic has its stories.
pub(super) async fn slicing(
    deps: &StepDeps,
    epic: &ItemRef,
    branch: &str,
    after: Option<RunId>,
) -> Result<bool, StepError> {
    if merged_since(deps, epic).await? {
        return Ok(false);
    }
    close_open_pr(deps, &deps.planning_repo, branch, after).await?;
    let url = deps.poller.config().remote.clone();
    let remote = &deps.planning_remote;
    let Some(tip) = remote.tip(&url, branch).await? else {
        return Ok(true);
    };
    let inspection = deps.driver.inspection(&deps.planning_repo).await?;
    match remote.delete_branch(&inspection, &url, branch, &tip).await {
        Ok(()) => Ok(true),
        Err(StepError::StaleBranch { branch, detail }) => {
            let note = format!(
                "the slicing branch `{branch}` moved while Loom removed it; Loom did not \
                 overwrite it: {detail}"
            );
            block::block(deps, epic, after, &note).await?;
            Ok(false)
        }
        Err(other) => Err(other),
    }
}
