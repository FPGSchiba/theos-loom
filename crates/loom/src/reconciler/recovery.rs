//! Recovery after a restart (plan Review Focus 2, R-e): before the first pass, the containers and
//! work directories a crashed Loom left are swept, and every run record without an end is closed
//! as interrupted, so that the rules start the same step again without using the retry.

use std::collections::HashSet;
use std::sync::Arc;

use loom_core::decider::BoxFuture;
use loom_core::run::{RunId, StopCause};
use loom_run::config::RunConfig;
use loom_run::workspace::Workspace;
use loom_store::runs::{RunEnd, RunStore};

use super::ReconcilerError;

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
/// runs' captures and refs in the inspection repositories (`inspect::sweep_runs`). What cannot be
/// removed is logged and stays: run ids are never used again, so it is in nobody's way, and a
/// worker must not be able to keep the server from starting.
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

/// Sweeps, then closes every open run record as interrupted. No run runs in this server yet, so
/// every record without an end was left by an earlier one.
///
/// # Errors
/// [`ReconcilerError::Sweep`] when the sweep fails; [`ReconcilerError::Store`] for the records.
pub(super) async fn recover(sweep: &Sweep, runs: &RunStore) -> Result<(), ReconcilerError> {
    sweep(HashSet::new())
        .await
        .map_err(ReconcilerError::Sweep)?;
    for run in runs.open().await? {
        tracing::warn!(run = %run.id.0, item = %run.key, "closing a run a restart left open as interrupted");
        // Marked first: a crash between the two leaves the record open and marked, which the next
        // recovery finishes; the other order would leave it ended and counted as a failure.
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
    Ok(())
}
