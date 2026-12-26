//! `retry` (R-f): the role's next attempt from a clean worktree after a failed run, or after a
//! slicing that was returned or closed.
//!
//! First what the failed attempt left on the remotes is cleaned up: its open pull request is closed
//! with a comment naming the run, and an implementer's branch is put back to where the attempt
//! started, the refined commit (a slicer's goes, as before every slicer: `start`) with
//! `git push --force-with-lease`, so a commit that Loom did not make is never overwritten. A
//! branch that is not where Loom's runs left it, or a lease that fails, blocks the item with that
//! as the reason. A refiner leaves nothing on the remotes (R-g). The lease-guarded push runs in
//! Loom's inspection repository of the repository, like every push Loom makes.

use loom_core::kit::Role;
use loom_core::run::RunId;
use loom_core::state::ItemRef;
use loom_store::runs::RunRow;

use super::{StepDeps, StepError, block, leftovers, start};
use crate::verdict::Report;

/// Cleans up after run `failed` and starts the role's next attempt.
///
/// # Errors
/// [`StepError`] when `gh`, git or a store fails before the new run starts; the next pass asks
/// again. A branch that cannot be reset safely blocks the item instead.
pub(super) async fn run(
    deps: &StepDeps,
    item: &ItemRef,
    role: Role,
    failed: RunId,
) -> Result<(), StepError> {
    let row = deps
        .stores
        .runs
        .get(failed)
        .await?
        .ok_or_else(|| StepError::Run {
            run: failed,
            reason: "it has no record".to_owned(),
        })?;
    let clean = match role {
        Role::Implementer => implementer(deps, item, &row).await?,
        // A refiner leaves nothing, and the start of every slicer cleans up after the one before.
        Role::Refiner | Role::Slicer => true,
    };
    if clean {
        start::run(
            deps,
            item,
            role,
            row.attempt.saturating_add(1),
            Some(failed),
        )
        .await?;
    }
    Ok(())
}

/// Closes the attempt's pull request and resets the story branch to the refined commit. `false`
/// when the item was blocked instead.
async fn implementer(deps: &StepDeps, item: &ItemRef, row: &RunRow) -> Result<bool, StepError> {
    let repo = deps.repos.find(&item.component).await?;
    leftovers::close_open_pr(deps, &repo.slug, &row.branch, Some(row.id)).await?;
    let runs = deps.stores.runs.runs_of(&item.project, &item.key).await?;
    let refined = runs
        .iter()
        .rev()
        .find(|r| r.role == Role::Refiner && Report::stored_passed(r))
        .and_then(|r| r.head_commit.clone())
        .ok_or_else(|| StepError::Run {
            run: row.id,
            reason: "the story has no refined commit to start over from".to_owned(),
        })?;
    let remote = &deps.component_remote;
    let Some(tip) = remote.tip(&repo.url, &row.branch).await? else {
        return Ok(true);
    };
    if tip == refined {
        return Ok(true);
    }
    // The branch is written by Loom's runs of the story alone: its tip is the refined commit or
    // the head of one of the story's runs. Anything else is somebody's work.
    let known = runs
        .iter()
        .any(|r| r.head_commit.as_deref() == Some(tip.as_str()));
    if !known {
        let note = format!(
            "the story branch `{}` is at {tip}, a commit no run of Loom made; Loom did not \
             overwrite it (run {})",
            row.branch, row.id
        );
        block::block(deps, item, Some(row.id), &note).await?;
        return Ok(false);
    }
    let inspection = deps.driver.inspection(&repo.slug).await?;
    remote
        .fetch_into(&inspection, &repo.url, &row.branch, &refined)
        .await?;
    match remote
        .force_branch(&inspection, &repo.url, &row.branch, Some(&refined), &tip)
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
