//! Whether a slicing still fits the planning repo when it is merged (R-o).
//!
//! The slicer numbered its stories from the planning repo as it was when its run began. Until its
//! pull request is merged Jann pushes backlog stories and Loom compliance stories, and each may take
//! a key the slicing gave out. The poller leaves out every story whose key another one carries, so
//! Loom checks what the merge would make with the branch as it is now, in its inspection repository,
//! before it merges.

use loom_store::runs::PrRow;

use super::{StepDeps, StepError, plan_check};

/// Why the slicing pull request `pr`, whose head is at `head`, must not be merged into the planning
/// repo's branch as it is now; `None` when it may.
///
/// # Errors
/// [`StepError`] when git, the planning remote or a store fails.
pub(super) async fn clash(
    deps: &StepDeps,
    pr: &PrRow,
    head: &str,
) -> Result<Option<String>, StepError> {
    let config = deps.poller.config();
    let (url, branch) = (config.remote.as_str(), config.branch.as_str());
    let slicer = deps
        .stores
        .runs
        .get(pr.run)
        .await?
        .ok_or_else(|| StepError::Run {
            run: pr.run,
            reason: "it has no record".to_owned(),
        })?;
    let remote = &deps.planning_remote;
    let repo = deps.driver.inspection(&deps.planning_repo).await?;
    let base = remote
        .tip(url, branch)
        .await?
        .ok_or_else(|| StepError::Plan(format!("the planning repo has no branch `{branch}`")))?;
    remote.fetch_into(&repo, url, branch, &base).await?;
    remote.fetch_into(&repo, url, &slicer.branch, head).await?;
    let Some(merged) = repo.merged_tree(&base, head).await? else {
        return Ok(Some(format!(
            "it conflicts with what `{branch}` has now ({base})"
        )));
    };
    let now = match plan_check::export(&repo, &base).await? {
        Ok(folder) => folder,
        Err(why) => return Err(StepError::Plan(why)),
    };
    let merged = match plan_check::export(&repo, &merged).await? {
        Ok(folder) => folder,
        Err(why) => return Ok(Some(why)),
    };
    Ok(plan_check::judge(now.path(), merged.path())
        .await?
        .err()
        .map(|why| format!("merged into what `{branch}` has now, `loom plan check` fails: {why}")))
}
