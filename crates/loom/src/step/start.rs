//! `start_run`: moves the item to its role's working state and runs the role's worker.
//!
//! The move happens inside the driver, at the moment the run has its id and is about to be
//! recorded, with that run as the cause ([`StartHook`]). Whatever comes of the run, the next pass
//! reads its record and decides (`finish`, `retry` or `block`); a run whose work is not to be
//! pushed has its capture removed here (its clone went when it was captured).

use loom_core::kit::Role;
use loom_core::run::RunId;
use loom_core::state::{Cause, EpicState, ItemRef, StoryState, Target};
use loom_run::config::KitRef;

use super::{StepDeps, StepError, leftovers, transition};
use crate::component_repo::slug_of;
use crate::driver::{RunPlan, RunResult, StartHook};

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

/// Starts `attempt` of `role` on `item` and waits for it to end. `after` is the run it retries.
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
    let result = deps.driver.run(plan, Some(hook)).await?;
    if !to_push(role, &result) {
        deps.driver.discard(result.run).await;
    }
    Ok(())
}

/// Whether a finish step pushes the run's work later: a passed run's, or, of an escalated one, which
/// blocks its item whatever its check says, a refiner's checkpoint only.
fn to_push(role: Role, result: &RunResult) -> bool {
    if result.escalated {
        role == Role::Refiner
    } else {
        result.passed()
    }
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

#[cfg(test)]
mod tests {
    use loom_core::kit::{BRIEF_FORMAT, Brief, DECIDER_TOOL, PLAN_ROOT};
    use loom_core::run::StopCause;

    use super::*;
    use crate::verdict::Report;

    fn ended(role: Role, passed: bool, escalated: bool) -> RunResult {
        let run = RunId::new();
        RunResult {
            run,
            cause: StopCause::Completed,
            report: passed.then(Report::default),
            escalated,
            head: None,
            brief: Brief {
                format: BRIEF_FORMAT,
                role,
                run_id: run,
                story_runs: vec![run],
                plan_root: PLAN_ROOT.into(),
                story: None,
                design_path: None,
                plan_path: None,
                output_dir: None,
                epic: None,
                decider_tool: DECIDER_TOOL.into(),
            },
        }
    }

    // An escalated run is blocked, whatever its check says (R-e), and only a refiner's work is then
    // pushed as its checkpoint: nobody would ever finish another's, or remove its capture.
    // AC: TU-05.4
    #[test]
    fn only_what_a_finish_step_pushes_keeps_its_capture() {
        for role in [Role::Refiner, Role::Implementer, Role::Slicer] {
            assert!(to_push(role, &ended(role, true, false)), "{role}");
            assert!(!to_push(role, &ended(role, false, false)), "{role}");
            for passed in [true, false] {
                assert_eq!(
                    to_push(role, &ended(role, passed, true)),
                    role == Role::Refiner,
                    "{role} {passed}"
                );
            }
        }
    }
}
