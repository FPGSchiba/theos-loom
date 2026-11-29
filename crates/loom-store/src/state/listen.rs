//! Waiting for `loom_state` notifications.

use sqlx::postgres::PgListener;

use super::StateStore;
use crate::StoreError;

/// The channel `apply` notifies on, with the project as payload.
const CHANNEL: &str = "loom_state";

/// A connection listening for moves.
///
/// It holds a connection of the store's pool for as long as it lives: drop it before
/// `pool.close()`, which waits for every connection. A pool closed while [`recv`](Self::recv)
/// waits makes it return an error (sqlx `PoolClosed`); a shutting-down caller treats that as a
/// clean end.
#[derive(Debug)]
pub struct StateListener {
    inner: PgListener,
}

impl StateStore {
    /// Starts listening for moves.
    ///
    /// # Errors
    /// Database errors.
    pub async fn listener(&self) -> Result<StateListener, StoreError> {
        let mut inner = PgListener::connect_with(&self.pool).await?;
        inner.listen(CHANNEL).await?;
        Ok(StateListener { inner })
    }
}

impl StateListener {
    /// Waits for the next move: `Some(project)`, or `None` when the connection was lost and
    /// re-established. Notifications sent meanwhile are gone, so the caller flushes everything.
    ///
    /// # Errors
    /// Database errors, among them `PoolClosed` when the pool is closed while waiting.
    pub async fn recv(&mut self) -> Result<Option<String>, StoreError> {
        let note = self.inner.try_recv().await?;
        if note.is_none() {
            tracing::warn!("state listener lost its connection and reconnected");
        }
        Ok(note.map(|n| n.payload().to_owned()))
    }
}
