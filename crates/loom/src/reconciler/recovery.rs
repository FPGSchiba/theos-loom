//! Recovery after a restart (plan Review Focus 2, R-e): before the first pass, the containers and
//! work directories a crashed Loom left are swept, and every run record without an end is closed
//! as interrupted, so that the rules start the same step again without using the retry.

use std::sync::Arc;

use loom_core::decider::BoxFuture;
use loom_core::run::StopCause;
use loom_run::config::RunConfig;
use loom_run::workspace::Workspace;
use loom_store::runs::{RunEnd, RunStore};
use time::OffsetDateTime;

use super::ReconcilerError;

/// What the server sweeps before its first pass: containers, networks and the data directory's
/// leftovers. Built by the server from what it has (see [`workspace_sweep`], [`podman_sweep`]).
pub type Sweep = Box<dyn Fn() -> BoxFuture<'static, Result<(), String>> + Send + Sync>;

/// A sweep that does nothing, for a server (or a test) with nothing to sweep.
pub fn no_sweep() -> Sweep {
    Box::new(|| Box::pin(async { Ok(()) }))
}

/// Sweeps the data directory (`Workspace::sweep`): leftover clones and half-made mirrors.
pub fn workspace_sweep(config: RunConfig) -> Sweep {
    let config = Arc::new(config);
    Box::new(move || {
        let config = Arc::clone(&config);
        Box::pin(async move { Workspace::sweep(&config).await.map_err(|e| e.to_string()) })
    })
}

/// Sweeps the containers and networks first (`PodmanLauncher::sweep`), then the data directory,
/// so that no container still holds a run's files when they are removed.
#[cfg(target_os = "linux")]
pub fn podman_sweep(launcher: Arc<loom_run::launcher::PodmanLauncher>, config: RunConfig) -> Sweep {
    let config = Arc::new(config);
    Box::new(move || {
        let (launcher, config) = (Arc::clone(&launcher), Arc::clone(&config));
        Box::pin(async move {
            launcher.sweep().await.map_err(|e| e.to_string())?;
            Workspace::sweep(&config).await.map_err(|e| e.to_string())
        })
    })
}

/// Sweeps, then closes every open run record as interrupted. No run runs in this server yet, so
/// every record without an end was left by an earlier one.
///
/// # Errors
/// [`ReconcilerError::Sweep`] when the sweep fails; [`ReconcilerError::Store`] for the records.
pub(super) async fn recover(sweep: &Sweep, runs: &RunStore) -> Result<(), ReconcilerError> {
    sweep().await.map_err(ReconcilerError::Sweep)?;
    for run in runs.open().await? {
        tracing::warn!(run = %run.id.0, item = %run.key, "closing a run a restart left open as interrupted");
        runs.end(
            run.id,
            &RunEnd {
                ended_at: OffsetDateTime::now_utc(),
                stop_cause: StopCause::Cancelled,
                verdict: None,
                cli_version: None,
                image_id: None,
                head_commit: None,
            },
        )
        .await?;
        runs.interrupt(run.id).await?;
    }
    Ok(())
}
