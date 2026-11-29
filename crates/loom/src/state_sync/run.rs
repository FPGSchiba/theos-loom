//! The sync's main loop: flush at start, then once per notification (spec §5.6, "At start").

use tokio_util::sync::CancellationToken;

use super::{StateSync, SyncError};

impl StateSync {
    /// Runs the sync until `shutdown` is cancelled.
    ///
    /// It removes a stale `<clone>/.git/index.lock` (the clone is the sync's own, R-o), starts
    /// listening, flushes once, then flushes on every move of the configured project and after
    /// a reconnect of the listener. Moves of other projects are ignored. A failed flush is
    /// logged and the loop goes on; the next notification retries, so there is no tight loop.
    /// Cancelling also interrupts a flush that waits out the interval. The listener is dropped
    /// before this returns, so it frees its pool connection.
    ///
    /// # Errors
    /// [`SyncError`] when the lock can't be removed, the listener can't start, or it fails for
    /// a reason other than a closed pool. A pool closed during shutdown is a clean end (`Ok`).
    pub async fn run(self, shutdown: CancellationToken) -> Result<(), SyncError> {
        let lock = self.config.clone.join(".git").join("index.lock");
        match tokio::fs::remove_file(&lock).await {
            Ok(()) => tracing::warn!(lock = %lock.display(), "removed a stale index.lock"),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }

        // Listening starts before the first flush, so no move falls between the two.
        let mut listener = self.store.listener().await?;
        if !self.flush_until(&shutdown).await {
            return Ok(());
        }
        loop {
            let note = tokio::select! {
                () = shutdown.cancelled() => return Ok(()),
                note = listener.recv() => note,
            };
            match note {
                Ok(Some(project)) if project != self.config.project => continue,
                Ok(_) => {}
                Err(loom_store::StoreError::Database(sqlx::Error::PoolClosed)) => return Ok(()),
                Err(error) => return Err(error.into()),
            }
            if !self.flush_until(&shutdown).await {
                return Ok(());
            }
        }
    }

    /// One flush whose failure is logged. `false` when `shutdown` ended it.
    async fn flush_until(&self, shutdown: &CancellationToken) -> bool {
        tokio::select! {
            () = shutdown.cancelled() => false,
            result = self.flush() => {
                if let Err(error) = result {
                    tracing::warn!(%error, "the state flush failed; the next move retries it");
                }
                true
            }
        }
    }
}
