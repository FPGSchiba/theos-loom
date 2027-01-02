//! The loop's steps (spec P05 §5.3): what Loom does for each [`Step`] the reconciler decides.
//!
//! One module per step, and [`execute`] is the one dispatch: a new step is one module and one
//! line there. Every step reaches the world through [`StepDeps`], moves items only through
//! `StateStore::apply` with an idempotency key (`transition`), and touches Git only through the
//! `git` CLI (T5). A step that fails returns a [`StepError`] and has moved nothing a later pass
//! cannot find again, and has counted no run (plan Review Focus 5); whose fault it was is told by
//! [`fault::of`], and it is tried again.
//!
//! Unix only, like the driver it runs.

mod block;
mod deps;
mod driver_port;
mod error;
pub mod fault;
mod finish;
mod finish_implementer;
mod finish_refiner;
mod finish_slicer;
mod intake;
mod leftovers;
mod loom_section;
mod merge_slicing;
mod moves;
mod plan_check;
mod pr_body;
mod pr_state;
mod remote;
mod repos;
mod retry;
mod return_slicing;
mod review_slicing;
mod settle;
mod slicing_fits;
mod slicing_seen;
mod start;
mod story_branch;
mod transition;

use std::sync::Arc;

use loom_core::reconcile::Step;

use crate::driver::{RunWatch, Unwatched};

pub use deps::{ANSWER_LIMIT, Identity, RoleCaps, StepDeps, StepSettings};
pub use driver_port::RunDriver;
pub use error::StepError;
pub use remote::Remote;
pub use repos::{ComponentRepo, ComponentRepos, PlanningRepos};

/// Executes one step.
///
/// # Errors
/// [`StepError`] when the step could not be done.
pub async fn execute(deps: &StepDeps, step: &Step) -> Result<(), StepError> {
    let nobody: Arc<dyn RunWatch> = Arc::new(Unwatched);
    execute_watched(deps, step, &nobody).await
}

/// Executes one step and tells `watch` how the run it starts goes, when it starts one.
///
/// # Errors
/// As [`execute`].
pub async fn execute_watched(
    deps: &StepDeps,
    step: &Step,
    watch: &Arc<dyn RunWatch>,
) -> Result<(), StepError> {
    match step {
        Step::IntakeEpic { epic } => intake::epic(deps, epic).await,
        Step::IntakeStory { story } => intake::story(deps, story).await,
        Step::StartRun {
            item,
            role,
            attempt,
        } => {
            start::decider_is_there(deps, watch).await?;
            start::run(deps, item, *role, *attempt, None, watch).await
        }
        Step::Settle { item, run } => settle::run(deps, item, *run).await,
        Step::Finish { item, run } => finish::run(deps, item, *run).await,
        Step::Retry { item, role, failed } => {
            start::decider_is_there(deps, watch).await?;
            retry::run(deps, item, *role, *failed, watch).await
        }
        Step::Block { item, runs, note } => block::run(deps, item, runs, note).await,
        Step::ReviewSlicing { epic, pr } => review_slicing::run(deps, epic, *pr).await,
        Step::MergeSlicing { epic, pr } => merge_slicing::run(deps, epic, *pr).await,
        Step::PollPr { item, pr } => pr_state::run(deps, item, *pr).await,
        Step::Move { item, to, cause } => moves::run(deps, item, *to, cause).await,
    }
}
