//! Whether the server stops, as everybody in the reconciler sees it.

use std::sync::{Arc, OnceLock};

use tokio_util::sync::CancellationToken;

/// The shutdown of the running loop; off until the loop runs.
#[derive(Debug, Clone, Default)]
pub(super) struct Stopping(Arc<OnceLock<CancellationToken>>);

impl Stopping {
    /// The server stops when `cancel` is cancelled. The loop runs once, so only the first call counts.
    pub(super) fn follow(&self, cancel: &CancellationToken) {
        self.0.get_or_init(|| cancel.clone());
    }

    pub(super) fn is_on(&self) -> bool {
        self.0.get().is_some_and(CancellationToken::is_cancelled)
    }

    /// Waits until the server stops.
    pub(super) async fn on(&self) {
        match self.0.get() {
            Some(cancel) => cancel.cancelled().await,
            None => std::future::pending().await,
        }
    }
}
