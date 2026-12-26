//! `retry` (R-f): the role's next attempt from a clean worktree after a failed run, or after a
//! slicing that was returned or closed.
//!
//! First what the failed attempt left on the remotes is cleaned up: its open pull request is closed
//! with a comment naming the run, and the story branch is put back to where the attempt started
//! (`story_branch`; a slicing branch goes, as before every slicer: `start`) with
//! `git push --force-with-lease`, so a commit that Loom did not make is never overwritten. A
//! branch that is not where Loom's runs left it, or a lease that fails, blocks the item with that
//! as the reason. The lease-guarded push runs in
//! Loom's inspection repository of the repository, like every push Loom makes.

use loom_core::kit::Role;
use loom_core::run::RunId;
use loom_core::state::ItemRef;
use loom_store::runs::RunRow;

use super::{StepDeps, StepError, leftovers, start, story_branch};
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
        Role::Refiner | Role::Implementer => story(deps, item, &row).await?,
        // The start of every slicer cleans up after the one before.
        Role::Slicer => true,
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

/// The commit the story branch goes back to for the next attempt after `row`: the refined commit
/// for an implementer; for a refiner where the failed run started, as a refiner may have pushed
/// although it should not (it has the implementer's credentials).
async fn start_of(deps: &StepDeps, item: &ItemRef, row: &RunRow) -> Result<String, StepError> {
    if row.role == Role::Refiner {
        return Ok(row.base_commit.clone());
    }
    deps.stores
        .runs
        .runs_of(&item.project, &item.key)
        .await?
        .iter()
        .rev()
        .find(|r| r.role == Role::Refiner && Report::stored_passed(r))
        .and_then(|r| r.head_commit.clone())
        .ok_or_else(|| StepError::Run {
            run: row.id,
            reason: "the story has no refined commit to start over from".to_owned(),
        })
}

/// Closes the attempt's pull request and resets the story branch to where the attempt started.
/// `false` when the item was blocked instead.
async fn story(deps: &StepDeps, item: &ItemRef, row: &RunRow) -> Result<bool, StepError> {
    let repo = deps.repos.find(&item.component).await?;
    leftovers::close_open_pr(deps, &repo.slug, &row.branch, Some(row.id)).await?;
    let to = start_of(deps, item, row).await?;
    story_branch::reset(deps, item, row, &repo, &to).await
}
