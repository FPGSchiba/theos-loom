//! `finish`: Loom's work after a run that passed or escalated, by the run's role: push a refiner's
//! branch (R-g), complete an implementer's pull request (R-n), open a slicer's pull request (R-o).
//! Each ends by closing the run, and can be repeated from any point before that (spec P05 §11.4): it
//! works in the repository the run's record names, whatever the configuration says by now.

use loom_core::kit::Role;
use loom_core::run::RunId;
use loom_core::state::ItemRef;

use super::{StepDeps, StepError, finish_implementer, finish_refiner, finish_slicer};
use crate::verdict::Report;

/// Finishes `run` of `item`.
///
/// # Errors
/// [`StepError`] when the run has no record, or a push, a `gh` call or a store fails; nothing has
/// moved then and the next pass asks again.
pub(super) async fn run(deps: &StepDeps, item: &ItemRef, run: RunId) -> Result<(), StepError> {
    let row = deps.record(run).await?;
    let escalated = deps.stores.runs.escalated(run).await?;
    if !escalated && !Report::stored_passed(&row) {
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
