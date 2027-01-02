//! `start_run`: moves the item to its role's working state and runs the role's worker.
//!
//! The move happens inside the driver, at the moment the run has its id and is about to be
//! recorded, with that run as the cause ([`StartHook`]). The step ends with the worker; the next pass
//! reads the run's record and decides (`settle`, `retry`, or the same start again).

use loom_core::kit::Role;
use loom_core::run::RunId;
use loom_core::state::{Cause, EpicState, ItemRef, StoryState, Target};
use loom_run::config::KitRef;
use loom_store::runs::RunRow;

use super::{StepDeps, StepError, leftovers, transition};
use crate::component_repo::slug_of;
use crate::driver::{RunPlan, StartHook};

/// The state an item is in while a worker of `role` works on it.
fn working_state(role: Role) -> Target {
    match role {
        Role::Refiner => Target::Story(StoryState::Refining),
        Role::Implementer => Target::Story(StoryState::Implementing),
        Role::Slicer => Target::Epic(EpicState::Slicing),
    }
}

/// The branch a role works on: a story's branch, or the epic's slicing branch.
pub(super) fn branch_of(role: Role, item: &ItemRef) -> String {
    match role {
        Role::Slicer => format!("loom/slice-{}", item.key),
        Role::Refiner | Role::Implementer => format!("story/{}", item.key),
    }
}

/// Starts `attempt` of `role` on `item` and waits for its worker to end. `after` is the run it retries.
///
/// A slicer always works from the planning repo's branch: what an earlier slicing left on its
/// branch (a rejected one, one a crash or an edit of the epic cut short) goes first. When it can't
/// be removed safely the epic is blocked and no run starts.
///
/// # Errors
/// [`StepError`] when the run cannot be made or recorded; the item has then not been moved to the
/// working state by a run that exists, and no run is counted.
pub(super) async fn run(
    deps: &StepDeps,
    item: &ItemRef,
    role: Role,
    attempt: u8,
    after: Option<RunId>,
) -> Result<(), StepError> {
    if role == Role::Slicer
        && !leftovers::slicing(deps, item, &branch_of(role, item), after).await?
    {
        return Ok(());
    }
    let plan = plan(deps, item, role, attempt).await?;
    let hook = move_hook(deps, item, role);
    deps.driver.run(plan, Some(hook)).await?;
    Ok(())
}

/// The plan of the recorded run `row` of `item`: where its data is, for what follows its end.
pub(super) async fn plan_of(
    deps: &StepDeps,
    item: &ItemRef,
    row: &RunRow,
) -> Result<RunPlan, StepError> {
    plan(deps, item, row.role, row.attempt).await
}

/// The run's plan: where it works, from what, with which caps.
async fn plan(
    deps: &StepDeps,
    item: &ItemRef,
    role: Role,
    attempt: u8,
) -> Result<RunPlan, StepError> {
    let config = deps.poller.config();
    let (repo_url, repo_slug, default_branch, earlier_runs) = match role {
        Role::Slicer => (
            config.remote.clone(),
            deps.planning_repo.clone(),
            config.branch.clone(),
            Vec::new(),
        ),
        Role::Refiner | Role::Implementer => {
            let repo = deps.repos.find(&item.component).await?;
            let earlier = deps
                .stores
                .runs
                .runs_of(&item.project, &item.key)
                .await?
                .into_iter()
                .map(|r| r.id)
                .collect();
            (repo.url, repo.slug, repo.default_branch, earlier)
        }
    };
    Ok(RunPlan {
        item: item.clone(),
        role,
        attempt,
        earlier_runs,
        planning: deps.poller.planning(),
        repo_url,
        repo_slug,
        branch: branch_of(role, item),
        default_branch,
        kit: deps.settings.kit.clone(),
        kit_slug: kit_slug(&deps.settings.kit)?,
        caps: deps.settings.caps.of(role),
        model: deps.settings.model.clone(),
    })
}

/// The kit's repository as `owner/name`.
fn kit_slug(kit: &KitRef) -> Result<String, StepError> {
    slug_of(&kit.repository).ok_or_else(|| {
        // Not the URL: it may hold a credential.
        StepError::Plan("the kit's repository names no owner and repository".to_owned())
    })
}

/// The move into the working state, run by the driver with the new run's id.
fn move_hook(deps: &StepDeps, item: &ItemRef, role: Role) -> StartHook {
    let (deps, item) = (deps.clone(), item.clone());
    Box::new(move |run| {
        Box::pin(async move {
            transition::apply(&deps, &item, working_state(role), Cause::RunStarted { run })
                .await
                .map(drop)
                .map_err(|e| e.to_string())
        })
    })
}
