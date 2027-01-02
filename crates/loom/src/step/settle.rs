//! `settle` (spec P05 §11.4): what is missing between the end of a run and its verdict. The driver does
//! it (`crate::driver`, `Driver::settle`); nothing of the item moves here. The next pass reads what the
//! run came to. When a fault of Loom's stops it, the run stays as it is and is settled again.

use loom_core::run::RunId;
use loom_core::state::ItemRef;

use super::{StepDeps, StepError, start};
use crate::driver::Settled;

/// Settles `run` of `item`.
///
/// # Errors
/// [`StepError::Driver`] for a fault of Loom's, [`StepError::Run`] for a run that has no record or has
/// not ended: its worker may still write into its clone.
pub(super) async fn run(deps: &StepDeps, item: &ItemRef, run: RunId) -> Result<(), StepError> {
    let row = deps.record(run).await?;
    if row.ended_at.is_none() {
        return Err(StepError::Run {
            run,
            reason: "it has not ended, so there is nothing to settle".to_owned(),
        });
    }
    if row.closed_at.is_some() {
        return Ok(());
    }
    let plan = start::plan_of(deps, item, &row).await?;
    let came_to = match deps.driver.settle(&row, &plan).await? {
        Settled::Judged(report) if report.passed() => "passed",
        Settled::Judged(_) => "failed its check",
        Settled::Kept => "captured, no verdict needed",
        Settled::NoCheckpoint => "nothing of it could be kept",
    };
    tracing::info!(%run, item = %item.key, came_to, "the run is settled");
    Ok(())
}

/// Closes `run` of `item`, whose work is given up, and removes its data.
///
/// # Errors
/// [`StepError`] when the run cannot be read or closed.
pub(crate) async fn discard(deps: &StepDeps, item: &ItemRef, run: RunId) -> Result<(), StepError> {
    let row = deps.record(run).await?;
    let plan = start::plan_of(deps, item, &row).await?;
    Ok(deps.driver.discard(run, &plan).await?)
}
