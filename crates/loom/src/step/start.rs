//! `start_run`: moves the item to its role's working state and runs the role's worker. Before anything
//! else the decider is asked whether it is there.
//!
//! The move happens inside the driver, at the moment the run has its id and is about to be
//! recorded, with that run as the cause ([`StartHook`]). The step ends with the worker; the next pass
//! reads the run's record and decides (`settle`, `retry`, or the same start again).

use std::sync::Arc;
use std::time::Duration;

use loom_core::decider::DeciderError;
use loom_core::fault::{Fault, Place};
use loom_core::kit::Role;
use loom_core::run::RunId;
use loom_core::state::{Cause, EpicState, ItemRef, StoryState, Target};
use loom_run::config::KitRef;

use super::{StepDeps, StepError, leftovers, transition};
use crate::component_repo::slug_of;
use crate::driver::{DriverError, Reached, RunPlan, RunWatch, StartHook};

/// How long the decider may take to say that it is there.
const ANSWER_LIMIT: Duration = Duration::from_secs(60);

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

/// Asks the decider whether it is there; one that does not say so in time is not.
pub(super) async fn ask_decider(deps: &StepDeps) -> Result<(), DeciderError> {
    tokio::time::timeout(ANSWER_LIMIT, deps.decider.available())
        .await
        .unwrap_or_else(|_| {
            let what = format!("no answer within {ANSWER_LIMIT:?}");
            Err(DeciderError::Unavailable(what))
        })
}

/// Makes sure that the decider is there before a run starts: no paid worker finds out that it is not.
///
/// # Errors
/// [`StepError::Decider`] when it is not.
pub(super) async fn decider_is_there(
    deps: &StepDeps,
    watch: &Arc<dyn RunWatch>,
) -> Result<(), StepError> {
    ask_decider(deps).await?;
    watch.reached(Reached::Decider).await;
    Ok(())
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
    watch: &Arc<dyn RunWatch>,
) -> Result<(), StepError> {
    if role == Role::Slicer
        && !leftovers::slicing(deps, item, &branch_of(role, item), after).await?
    {
        return Ok(());
    }
    let plan = plan(deps, item, role, attempt).await?;
    let hook = move_hook(deps, item, role);
    deps.driver.run(plan, Some(hook), Arc::clone(watch)).await?;
    Ok(())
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
        // Not the URL: it may hold a credential. The configuration is the host's.
        let what = "the kit's repository names no owner and repository";
        DriverError::Prepare(Fault::new(Place::Host, what)).into()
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
