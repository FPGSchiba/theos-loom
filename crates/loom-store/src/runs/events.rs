//! The typed events of a run.

use loom_core::run::{RunEvent, RunId};
use sqlx::types::Json;

use super::RunStore;
use crate::StoreError;
use crate::worker_text::Jsonb;

impl RunStore {
    /// Records event number `seq` (from 1) of a run.
    ///
    /// # Errors
    /// Database errors; a `seq` used twice is a unique violation.
    pub async fn event(&self, run: RunId, seq: i32, event: &RunEvent) -> Result<(), StoreError> {
        sqlx::query("insert into run_events (run_id, seq, event) values ($1, $2, $3)")
            .bind(run.0)
            .bind(seq)
            .bind(Jsonb(event))
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The events of a run, in `seq` order.
    ///
    /// # Errors
    /// Database errors; an unreadable stored event is a decode error.
    pub async fn events(&self, run: RunId) -> Result<Vec<RunEvent>, StoreError> {
        let rows: Vec<(Json<RunEvent>,)> =
            sqlx::query_as("select event from run_events where run_id = $1 order by seq")
                .bind(run.0)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows.into_iter().map(|(e,)| e.0).collect())
    }
}
