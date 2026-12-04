//! The decider calls of a run.

use loom_core::kit::{AskDecider, DeciderReply};
use loom_core::run::RunId;
use sqlx::types::Json;
use time::OffsetDateTime;

use super::{DeciderCall, RunStore};
use crate::StoreError;

type CallRow = (
    i32,
    Json<AskDecider>,
    Option<Json<DeciderReply>>,
    Option<String>,
    String,
    OffsetDateTime,
);

impl RunStore {
    /// Records a decider call of a run.
    ///
    /// # Errors
    /// Database errors; a `seq` used twice is a unique violation.
    pub async fn call(&self, run: RunId, call: &DeciderCall) -> Result<(), StoreError> {
        sqlx::query(
            "insert into decider_calls (run_id, seq, ask, reply, error, head, at) \
             values ($1, $2, $3, $4, $5, $6, $7)",
        )
        .bind(run.0)
        .bind(call.seq)
        .bind(Json(&call.ask))
        .bind(call.reply.as_ref().map(Json))
        .bind(&call.error)
        .bind(&call.head)
        .bind(call.at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The decider calls of a run, in `seq` order.
    ///
    /// # Errors
    /// Database errors; an unreadable stored call is a decode error.
    pub async fn calls(&self, run: RunId) -> Result<Vec<DeciderCall>, StoreError> {
        let rows: Vec<CallRow> = sqlx::query_as(
            "select seq, ask, reply, error, head, at from decider_calls \
             where run_id = $1 order by seq",
        )
        .bind(run.0)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|(seq, ask, reply, error, head, at)| DeciderCall {
                seq,
                ask: ask.0,
                reply: reply.map(|r| r.0),
                error,
                head,
                at,
            })
            .collect())
    }
}
