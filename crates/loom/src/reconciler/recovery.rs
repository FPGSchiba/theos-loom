//! Recovery after a restart (plan Review Focus 2, R-e, spec P05 §11.4), before the first pass.
//!
//! 1. Every run record without an end is ended as interrupted, so that the rules go on from there
//!    without using the retry. No run runs in this server yet, so an earlier one left it.
//! 2. The containers, clones and captures a crashed Loom left are swept, but for the data of the runs
//!    whose item still needs it: a run to settle, or one whose finish is not done.
//! 3. Every other ended run is closed.
//!
//! What is kept is read from the records, after step 1. When they cannot be read nothing is swept. A
//! crash between two of the steps, or within one, is found by the next start in the same way.

use std::collections::HashSet;
use std::sync::Arc;

use loom_core::decider::BoxFuture;
use loom_core::kit::Role;
use loom_core::reconcile::RunOutcome;
use loom_core::run::{RunId, StopCause};
use loom_run::config::RunConfig;
use loom_run::workspace::Workspace;
use loom_store::StoreError;
use loom_store::runs::{RunEnd, RunRow, RunStore};

use super::ReconcilerError;
use crate::facts::outcome_of_ended;

/// What the server sweeps before its first pass: containers, networks and the data directory's
/// leftovers. The server builds it from what it has: [`workspace_sweep`], and on Linux, run first,
/// `PodmanLauncher::sweep`, so that no container still holds a run's files when they are removed. It
/// is given the runs whose data must stay.
pub type Sweep =
    Box<dyn Fn(HashSet<RunId>) -> BoxFuture<'static, Result<(), String>> + Send + Sync>;

/// A sweep that does nothing, for a server (or a test) with nothing to sweep.
pub fn no_sweep() -> Sweep {
    Box::new(|_| Box::pin(async { Ok(()) }))
}

/// Sweeps the data directory: leftover clones and half-made mirrors (`Workspace::sweep`), and the
/// runs' captures and refs in the inspection repositories (`inspect::sweep_runs`), but for the runs
/// it is given. What cannot be removed is logged and stays: run ids are never used again, so it is
/// in nobody's way, and a worker must not be able to keep the server from starting.
pub fn workspace_sweep(config: RunConfig) -> Sweep {
    let config = Arc::new(config);
    Box::new(move |keep| {
        let config = Arc::clone(&config);
        Box::pin(async move {
            if let Err(error) = Workspace::sweep(&config, &keep).await {
                tracing::warn!(%error, "a leftover of the data directory stays");
            }
            if let Err(error) = crate::inspect::sweep_runs(&config.data_dir, &keep).await {
                tracing::warn!(%error, "a leftover of a run's data stays");
            }
            Ok(())
        })
    })
}

/// Ends every open run record as interrupted, sweeps, and closes the runs that are over.
///
/// # Errors
/// [`ReconcilerError::Sweep`] when the sweep fails, before anything is closed;
/// [`ReconcilerError::Store`] for the records.
pub(super) async fn recover(sweep: &Sweep, runs: &RunStore) -> Result<(), ReconcilerError> {
    for run in runs.open().await? {
        tracing::warn!(run = %run.id, item = %run.key, "ending a run a restart left open as interrupted");
        // Marked first: a crash between the two leaves the record open and marked, which the next
        // recovery finishes.
        runs.interrupt(run.id).await?;
        runs.end(
            run.id,
            &RunEnd {
                stop_cause: StopCause::Cancelled,
                verdict: None,
                cli_version: None,
                image_id: None,
                head_commit: None,
                // Nobody knows any more, so it counts as if it had (as a run whose task failed).
                worked: true,
            },
        )
        .await?;
    }
    let keep = needed(runs).await?;
    for run in &keep {
        tracing::info!(%run, "a run that ended before the restart goes on from where it was");
    }
    sweep(keep.clone()).await.map_err(ReconcilerError::Sweep)?;
    Ok(runs.close_all_but(&keep).await?)
}

/// The runs whose data their item still needs.
async fn needed(runs: &RunStore) -> Result<HashSet<RunId>, StoreError> {
    let mut keep = HashSet::new();
    for row in runs.unclosed().await? {
        if needs(runs, &row).await? {
            keep.insert(row.id);
        }
    }
    Ok(keep)
}

/// The ended runs that are not closed and that nobody needs: what a start closes at once, and a pass
/// when it finds them.
pub(super) async fn over(runs: &RunStore) -> Result<Vec<RunRow>, StoreError> {
    let mut over = runs.given_up().await?;
    for row in runs.unclosed().await? {
        if !needs(runs, &row).await? {
            over.push(row);
        }
    }
    Ok(over)
}

/// Whether the item of `row`, its latest run, still needs the run's data.
async fn needs(runs: &RunStore, row: &RunRow) -> Result<bool, StoreError> {
    let escalated = runs.escalated(row.id).await?;
    Ok(match outcome_of_ended(row, escalated) {
        RunOutcome::Unsettled => true,
        // A slicing whose pull request is recorded has been finished.
        RunOutcome::Passed => {
            row.role != Role::Slicer
                || !runs
                    .prs_of(&row.project, row.kind, &row.key)
                    .await?
                    .iter()
                    .any(|pr| pr.run == row.id)
        }
        // Its checkpoint is still to be pushed.
        RunOutcome::Escalated => row.role == Role::Refiner,
        RunOutcome::Running | RunOutcome::Failed { .. } | RunOutcome::NotCounted { .. } => false,
    })
}
