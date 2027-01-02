//! The decider calls of a run.

use loom_core::kit::{AskDecider, DeciderReply};
use loom_core::run::RunId;
use sqlx::types::Json;
use time::OffsetDateTime;

use super::{DeciderCall, RunStore};
use crate::StoreError;
use crate::worker_text::{Jsonb, text};

type CallRow = (
    i32,
    Json<AskDecider>,
    Option<Json<DeciderReply>>,
    Option<String>,
    String,
    Option<String>,
    Option<Vec<u8>>,
    Option<String>,
    OffsetDateTime,
    bool,
);

impl RunStore {
    /// Records a decider call of a run.
    ///
    /// # Errors
    /// Database errors; a `seq` used twice is a unique violation.
    pub async fn call(&self, run: RunId, call: &DeciderCall) -> Result<(), StoreError> {
        sqlx::query(
            "insert into decider_calls (run_id, seq, ask, reply, error, story, document_sha256, \
             document, builder_check, at, unanswered) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
        )
        .bind(run.0)
        .bind(call.seq)
        .bind(Jsonb(&call.ask))
        .bind(call.reply.as_ref().map(Jsonb))
        .bind(call.error.as_deref().map(text))
        .bind(&call.story)
        .bind(&call.document_sha256)
        .bind(&call.document)
        .bind(call.builder_check.as_deref().map(text))
        .bind(call.at)
        .bind(call.unanswered)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Whether the decider escalated a call of `run` to a human ([`DeciderCall::escalated`]),
    /// without reading the calls and the documents they hold: the reconciler asks it of every run of
    /// every item on each pass.
    ///
    /// # Errors
    /// Database errors.
    pub async fn escalated(&self, run: RunId) -> Result<bool, StoreError> {
        let (found,): (bool,) = sqlx::query_as(
            "select exists (select 1 from decider_calls \
             where run_id = $1 and reply ->> 'outcome' = 'escalated')",
        )
        .bind(run.0)
        .fetch_one(&self.pool)
        .await?;
        Ok(found)
    }

    /// The decider calls of a run, in `seq` order.
    ///
    /// # Errors
    /// Database errors; an unreadable stored call is a decode error.
    pub async fn calls(&self, run: RunId) -> Result<Vec<DeciderCall>, StoreError> {
        let rows: Vec<CallRow> = sqlx::query_as(
            "select seq, ask, reply, error, story, document_sha256, document, builder_check, at, \
             unanswered from decider_calls where run_id = $1 order by seq",
        )
        .bind(run.0)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(
                |(
                    seq,
                    ask,
                    reply,
                    error,
                    story,
                    document_sha256,
                    document,
                    builder_check,
                    at,
                    unanswered,
                )| {
                    DeciderCall {
                        seq,
                        ask: ask.0,
                        reply: reply.map(|r| r.0),
                        error,
                        story,
                        document_sha256,
                        document,
                        builder_check,
                        at,
                        unanswered,
                    }
                },
            )
            .collect())
    }
}
