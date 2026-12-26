//! A run's events into `RunStore` (spec §5.4 step 2).

use loom_core::run::{RunEvent, RunId};
use loom_store::runs::RunStore;
use tokio::sync::{mpsc, watch};

/// Whether the run's row exists yet; events are stored only once it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Recorded {
    /// Not yet: the run is still being prepared.
    Pending,
    /// The row is there.
    Yes,
    /// There will be no row: the run could not be prepared.
    Never,
}

/// What the events told of the run.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Seen {
    /// The CLI's version.
    pub cli_version: Option<String>,
    /// The image the run ran in.
    pub image_id: Option<String>,
    /// How many events were stored.
    pub stored: i32,
}

/// Stores the events of `run` as they come, numbered from 1, until the runner closes the channel.
///
/// The runner sends its first events before the run's row exists; they wait in the channel until
/// `recorded` says it does, or are dropped when it never will. A store error is logged and the
/// next event goes on: the channel must be read to its end, or the run would wait for it.
pub(super) async fn store(
    runs: RunStore,
    run: RunId,
    mut events: mpsc::Receiver<RunEvent>,
    mut recorded: watch::Receiver<Recorded>,
) -> Seen {
    let ready = recorded
        .wait_for(|r| *r != Recorded::Pending)
        .await
        .is_ok_and(|r| *r == Recorded::Yes);
    let mut seen = Seen::default();
    while let Some(event) = events.recv().await {
        match &event {
            RunEvent::CliVersion { version } => seen.cli_version = Some(version.clone()),
            RunEvent::Image { id } => seen.image_id = Some(id.clone()),
            _ => {}
        }
        if !ready {
            continue;
        }
        match runs.event(run, seen.stored + 1, &event).await {
            Ok(()) => seen.stored += 1,
            Err(e) => tracing::warn!(%run, "cannot store an event of the run: {e}"),
        }
    }
    seen
}
