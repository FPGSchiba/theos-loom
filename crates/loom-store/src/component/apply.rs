//! Applying one pause change in one transaction (spec P06 §5.7).

use loom_core::component::{ComponentStatus, PauseCause, PauseKind};
use sqlx::types::Json;
use sqlx::{Postgres, Transaction};

use super::{ComponentStore, PauseChange, PauseRequest};
use crate::StoreError;
use crate::state::name_of;
use crate::worker_text::Jsonb;

const SEQ_CONSTRAINT: &str = "component_events_seq_key";
const IDEMPOTENCY_CONSTRAINT: &str = "component_events_idempotency_key";

type Tx<'a> = Transaction<'a, Postgres>;

/// The event columns the change is stored in: `kind` and `cause`.
fn columns(change: &PauseChange) -> Result<(&'static str, serde_json::Value), StoreError> {
    Ok(match change {
        PauseChange::Pause(cause) => ("pause", serde_json::to_value(cause)?),
        PauseChange::Clear(kind) => ("clear", serde_json::to_value(kind)?),
    })
}

/// The change an event row stores.
pub(super) fn change_of(
    project: &str,
    component: &str,
    kind: &str,
    cause: serde_json::Value,
) -> Result<PauseChange, StoreError> {
    let corrupt = |detail: String| StoreError::Corrupt {
        item: format!("{project}/{component}"),
        detail,
    };
    match kind {
        "pause" => serde_json::from_value::<PauseCause>(cause)
            .map(PauseChange::Pause)
            .map_err(|e| corrupt(format!("unreadable pause cause: {e}"))),
        "clear" => serde_json::from_value::<PauseKind>(cause)
            .map(PauseChange::Clear)
            .map_err(|e| corrupt(format!("unreadable clear kind: {e}"))),
        other => Err(corrupt(format!("unknown event kind {other}"))),
    }
}

/// The status after `change`.
pub(super) fn next(status: ComponentStatus, change: &PauseChange) -> ComponentStatus {
    match change {
        PauseChange::Pause(cause) => status.with(cause.clone()),
        PauseChange::Clear(kind) => status.without(*kind),
    }
}

/// Step 1: the status stored under the request's idempotency key, if the change is the same.
async fn replay(
    tx: &mut Tx<'_>,
    request: &PauseRequest,
) -> Result<Option<ComponentStatus>, StoreError> {
    let stored: Option<(String, String, serde_json::Value, Json<ComponentStatus>)> =
        sqlx::query_as(
            "select component, kind, cause, status from component_events \
             where project = $1 and idempotency_key = $2",
        )
        .bind(&request.component.project)
        .bind(&request.idempotency_key)
        .fetch_optional(&mut **tx)
        .await?;
    let Some((component, kind, cause, status)) = stored else {
        return Ok(None);
    };
    let change = change_of(&request.component.project, &component, &kind, cause)?;
    if component == request.component.component && change == request.change {
        Ok(Some(status.0))
    } else {
        Err(StoreError::IdempotencyMismatch {
            key: request.idempotency_key.clone(),
        })
    }
}

/// Maps the unique violations of the insert to [`StoreError::Conflict`].
fn insert_error(error: sqlx::Error, request: &PauseRequest) -> StoreError {
    if let sqlx::Error::Database(db) = &error
        && db.code().as_deref() == Some("23505")
    {
        match db.constraint() {
            Some(SEQ_CONSTRAINT) => {
                return StoreError::Conflict {
                    key: request.component.component.clone(),
                };
            }
            Some(IDEMPOTENCY_CONSTRAINT) => {
                return StoreError::Conflict {
                    key: request.idempotency_key.clone(),
                };
            }
            _ => {}
        }
    }
    StoreError::Database(error)
}

impl ComponentStore {
    /// Applies a change: the stored result when the idempotency key was used for the same
    /// change, else a new event, the updated status and a `loom_state` notification (sent on
    /// commit). Returns the status after the change.
    ///
    /// # Errors
    /// [`StoreError::IdempotencyMismatch`], [`StoreError::Conflict`] when a concurrent change
    /// won, and database errors. Nothing is stored on an error.
    pub async fn change(&self, request: &PauseRequest) -> Result<ComponentStatus, StoreError> {
        let c = &request.component;
        let (kind, cause) = columns(&request.change)?;
        let mut tx = self.pool.begin().await?;

        // 1. The idempotency key (checked again once the lock is held, step 2).
        if let Some(status) = replay(&mut tx, request).await? {
            return Ok(status);
        }

        // 2. Lock the component's row; none means "no events yet".
        let row: Option<(Json<ComponentStatus>, i32)> = sqlx::query_as(
            "select status, seq from component_state \
             where project = $1 and component = $2 for update",
        )
        .bind(&c.project)
        .bind(&c.component)
        .fetch_optional(&mut *tx)
        .await?;
        if row.is_some()
            && let Some(status) = replay(&mut tx, request).await?
        {
            return Ok(status);
        }
        let (before, seq) = row.map_or((ComponentStatus::Active, 1), |(s, n)| (s.0, n + 1));

        // 3. The new status.
        let status = next(before, &request.change);

        // 4. Event, current status, notification.
        sqlx::query(
            "insert into component_events \
             (project, component, seq, kind, cause, status, actor, idempotency_key) \
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(&c.project)
        .bind(&c.component)
        .bind(seq)
        .bind(kind)
        .bind(Jsonb(&cause))
        .bind(Jsonb(&status))
        .bind(name_of(&request.actor)?)
        .bind(&request.idempotency_key)
        .execute(&mut *tx)
        .await
        .map_err(|e| insert_error(e, request))?;
        sqlx::query(
            "insert into component_state (project, component, status, seq) \
             values ($1, $2, $3, $4) \
             on conflict (project, component) do update \
             set status = excluded.status, seq = excluded.seq",
        )
        .bind(&c.project)
        .bind(&c.component)
        .bind(Jsonb(&status))
        .bind(seq)
        .execute(&mut *tx)
        .await?;
        sqlx::query("select pg_notify('loom_state', $1)")
            .bind(&c.project)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        let (project, component, actor) = (&c.project, &c.component, request.actor);
        tracing::info!(%project, %component, kind, ?actor, "component pause changed");
        Ok(status)
    }
}
