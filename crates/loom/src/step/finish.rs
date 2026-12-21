//! `finish`: Loom's work after a run that passed or escalated, by the run's role: push a refiner's
//! branch (R-g), complete an implementer's pull request (R-n), open a slicer's pull request (R-o).

use loom_core::kit::{Outcome, Role};
use loom_core::run::RunId;
use loom_core::state::ItemRef;
use loom_store::runs::{DeciderCall, RunRow};

use super::{StepDeps, StepError, finish_implementer, finish_refiner, finish_slicer};
use crate::verdict::Report;

/// Finishes `run` of `item`.
///
/// # Errors
/// [`StepError`] when the run has no record, or a push, a `gh` call or a store fails; nothing has
/// moved then and the next pass asks again.
pub(super) async fn run(deps: &StepDeps, item: &ItemRef, run: RunId) -> Result<(), StepError> {
    let row = deps
        .stores
        .runs
        .get(run)
        .await?
        .ok_or_else(|| StepError::Run {
            run,
            reason: "it has no record".to_owned(),
        })?;
    let calls = deps.stores.runs.calls(run).await?;
    let escalated = calls.iter().any(escalated);
    if !escalated && !passed(&row) {
        return Err(StepError::Run {
            run,
            reason: "it neither passed nor escalated, so there is nothing to finish".to_owned(),
        });
    }
    match row.role {
        Role::Refiner => finish_refiner::run(deps, item, &row, escalated).await,
        Role::Implementer => finish_implementer::run(deps, item, &row).await,
        Role::Slicer => finish_slicer::run(deps, item, &row).await,
    }
}

/// Whether the decider escalated this call.
fn escalated(call: &DeciderCall) -> bool {
    call.reply
        .as_ref()
        .is_some_and(|r| r.outcome == Outcome::Escalated)
}

/// Whether the run's stored verdict found nothing undone.
pub(super) fn passed(row: &RunRow) -> bool {
    row.verdict
        .as_ref()
        .and_then(|v| serde_json::from_value::<Report>(v.clone()).ok())
        .is_some_and(|r| r.passed())
}
