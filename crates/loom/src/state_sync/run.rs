//! The sync's main loop: flush at start, then once per notification (spec §5.6, "At start").

use loom_store::StoreError;
use tokio_util::sync::CancellationToken;

use super::{StateSync, SyncError};
use crate::git_locks::remove_stale_locks;

/// What the loop does with one result of `recv`.
#[derive(Debug, PartialEq, Eq)]
enum Wake {
    /// A move of another project: nothing to do.
    Ignore,
    /// Flush.
    Flush,
    /// The pool was closed: end cleanly.
    Closed,
    /// Any other error: wait one interval, then listen (and flush) again.
    Retry,
}

/// Decides what a `recv` result means for the sync of `project`.
fn classify(note: &Result<Option<String>, StoreError>, project: &str) -> Wake {
    match note {
        Ok(Some(p)) if p != project => Wake::Ignore,
        Ok(_) => Wake::Flush,
        Err(StoreError::Database(sqlx::Error::PoolClosed)) => Wake::Closed,
        Err(_) => Wake::Retry,
    }
}

impl StateSync {
    /// Runs the sync until `shutdown` is cancelled.
    ///
    /// It removes every stale `*.lock` file under `<clone>/.git` (a killed git leaves them; the
    /// clone is the sync's own, R-o), starts listening, flushes once, then flushes on every move of the configured project and after
    /// a reconnect of the listener. Moves of other projects are ignored.
    ///
    /// A failed flush is logged, and the sync flushes again after one interval even when no
    /// move arrives, until a flush succeeds (the interval wait on the clock keeps this from
    /// being a tight loop); the locks are removed again before such a retry, and a lock that can't be removed then
    /// is logged and fails that attempt only (no flush; the next interval tries again). A listener error other than a closed pool is logged too: the sync
    /// waits one interval, flushes and listens again, so a database restart does not end it.
    /// Cancelling also interrupts a flush or a wait on the clock. The listener is dropped before
    /// this returns, so it frees its pool connection.
    ///
    /// # Errors
    /// [`SyncError`] when a lock can't be removed at start or the listener can't start. A pool closed
    /// during shutdown is a clean end (`Ok`).
    pub async fn run(self, shutdown: CancellationToken) -> Result<(), SyncError> {
        remove_stale_locks(&self.config.clone).await?;

        // Listening starts before the first flush, so no move falls between the two.
        let mut listener = self.store.listener().await?;
        let interval = self.config.interval;
        let Some(mut failed) = self.flush_until(&shutdown).await else {
            return Ok(());
        };
        loop {
            let wake = tokio::select! {
                () = shutdown.cancelled() => return Ok(()),
                note = listener.recv() => {
                    let wake = classify(&note, &self.config.project);
                    if let Err(error) = &note {
                        tracing::warn!(%error, "the state listener failed");
                    }
                    wake
                }
                // A failed flush is retried after one interval.
                () = self.clock.sleep(interval), if failed => Wake::Flush,
            };
            match wake {
                Wake::Ignore => continue,
                Wake::Closed => return Ok(()),
                Wake::Retry => {
                    tokio::select! {
                        () = shutdown.cancelled() => return Ok(()),
                        () = self.clock.sleep(interval) => {}
                    }
                }
                Wake::Flush => {}
            }
            if failed {
                // The failed flush may have been killed mid-command. A lock that can't be
                // removed fails this attempt only; the next interval tries again.
                if let Err(error) = remove_stale_locks(&self.config.clone).await {
                    tracing::warn!(%error, "stale git locks could not be removed; retrying after the interval");
                    continue;
                }
            }
            let Some(now_failed) = self.flush_until(&shutdown).await else {
                return Ok(());
            };
            failed = now_failed;
        }
    }

    /// One flush whose failure is logged: `Some(failed)`, or `None` when `shutdown` ended it.
    async fn flush_until(&self, shutdown: &CancellationToken) -> Option<bool> {
        tokio::select! {
            () = shutdown.cancelled() => None,
            result = self.flush() => Some(match result {
                Ok(_) => false,
                Err(error) => {
                    tracing::warn!(%error, "the state flush failed; retrying after the interval");
                    true
                }
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-02.3
    #[test]
    fn recv_results_are_classified() {
        assert_eq!(classify(&Ok(Some("a".into())), "a"), Wake::Flush);
        assert_eq!(classify(&Ok(Some("b".into())), "a"), Wake::Ignore);
        assert_eq!(classify(&Ok(None), "a"), Wake::Flush);
        let closed = Err(StoreError::Database(sqlx::Error::PoolClosed));
        assert_eq!(classify(&closed, "a"), Wake::Closed);
        let other = Err(StoreError::Database(sqlx::Error::PoolTimedOut));
        assert_eq!(classify(&other, "a"), Wake::Retry);
    }
}
