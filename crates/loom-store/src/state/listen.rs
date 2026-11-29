//! Waiting for `loom_state` notifications.

use sqlx::postgres::PgListener;

use super::StateStore;
use crate::StoreError;

/// The channel `apply` notifies on, with the project as payload.
const CHANNEL: &str = "loom_state";

/// A connection listening for moves.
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
    /// Database errors, for example when the pool is closed.
    pub async fn recv(&mut self) -> Result<Option<String>, StoreError> {
        Ok(self
            .inner
            .try_recv()
            .await?
            .map(|note| note.payload().to_owned()))
    }
}
