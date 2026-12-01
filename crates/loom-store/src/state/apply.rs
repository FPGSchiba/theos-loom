//! Applying one move in one transaction (spec P02 §5.4).

use loom_core::state::{EpicStatus, IllegalTransition, ItemKind, ItemRef, ItemStatus, StoryStatus};
use sqlx::{Postgres, Transaction};

use super::rows::{CURRENT_COLUMNS, CurrentRow, EVENT_COLUMNS, EventRow, name_of};
use super::{MoveRequest, StateStore, StoredEvent, Target};
use crate::StoreError;

const SEQ_CONSTRAINT: &str = "state_events_seq_key";
const IDEMPOTENCY_CONSTRAINT: &str = "state_events_idempotency_key";

/// Maps the unique violations of the insert to [`StoreError::Conflict`].
fn insert_error(error: sqlx::Error, request: &MoveRequest) -> StoreError {
    if let sqlx::Error::Database(db) = &error
        && db.code().as_deref() == Some("23505")
    {
        match db.constraint() {
            Some(SEQ_CONSTRAINT) => {
                return StoreError::Conflict {
                    key: request.item.key.clone(),
                };
            }
            // The same key raced: the caller asks again and gets the stored event or a mismatch.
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

impl Target {
    fn kind(self) -> ItemKind {
        match self {
            Self::Epic(_) => ItemKind::Epic,
            Self::Story(_) => ItemKind::Story,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Epic(s) => s.name(),
            Self::Story(s) => s.name(),
        }
    }

    /// The status after the move, from the current one.
    pub(super) fn next(self, current: Option<ItemStatus>) -> Result<ItemStatus, IllegalTransition> {
        Ok(match self {
            Self::Epic(to) => {
                let from = match current {
                    Some(ItemStatus::Epic(s)) => Some(s),
                    _ => None,
                };
                ItemStatus::Epic(EpicStatus::next(from, to)?)
            }
            Self::Story(to) => {
                let from = match current {
                    Some(ItemStatus::Story(s)) => Some(s),
                    _ => None,
                };
                ItemStatus::Story(StoryStatus::next(from, to)?)
            }
        })
    }
}

type Tx<'a> = Transaction<'a, Postgres>;

/// Step 1: the event stored under the request's idempotency key, if the move is the same.
async fn replay(tx: &mut Tx<'_>, request: &MoveRequest) -> Result<Option<StoredEvent>, StoreError> {
    let stored: Option<EventRow> = sqlx::query_as(&format!(
        "select {EVENT_COLUMNS} from state_events where project = $1 and idempotency_key = $2"
    ))
    .bind(&request.item.project)
    .bind(&request.idempotency_key)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = stored else { return Ok(None) };
    let event = row.into_event()?;
    if event.item.kind == request.item.kind
        && event.item.key == request.item.key
        && event.to.name() == request.to.name()
    {
        Ok(Some(event))
    } else {
        Err(StoreError::IdempotencyMismatch {
            key: request.idempotency_key.clone(),
        })
    }
}

/// Step 2 for a story seen for the first time: its epic needs a state (R-r).
async fn require_epic(tx: &mut Tx<'_>, item: &ItemRef) -> Result<(), StoreError> {
    let Some(epic_key) = &item.epic else {
        return Ok(());
    };
    let seen: Option<(i32,)> = sqlx::query_as(
        "select 1 from current_state \
         where project = $1 and kind = 'epic' and key = $2 and component = $3",
    )
    .bind(&item.project)
    .bind(epic_key)
    .bind(&item.component)
    .fetch_optional(&mut **tx)
    .await?;
    if seen.is_some() {
        Ok(())
    } else {
        Err(StoreError::UnknownEpic {
            project: item.project.clone(),
            component: item.component.clone(),
            epic: epic_key.clone(),
        })
    }
}

/// What step 4 writes.
struct Write<'a> {
    request: &'a MoveRequest,
    kind: &'a str,
    seq: i32,
    component: &'a str,
    epic: Option<&'a str>,
    from: Option<ItemStatus>,
    to: ItemStatus,
}

impl Write<'_> {
    async fn insert_event(&self, tx: &mut Tx<'_>) -> Result<StoredEvent, StoreError> {
        let item = &self.request.item;
        let inserted: Result<EventRow, sqlx::Error> = sqlx::query_as(&format!(
            "insert into state_events (project, kind, key, seq, component, epic_key, from_state, \
             from_blocked_from, to_state, blocked_from, actor, cause, idempotency_key) \
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
             returning {EVENT_COLUMNS}"
        ))
        .bind(&item.project)
        .bind(self.kind)
        .bind(&item.key)
        .bind(self.seq)
        .bind(self.component)
        .bind(self.epic)
        .bind(self.from.map(ItemStatus::name))
        .bind(self.from.and_then(ItemStatus::blocked_from_name))
        .bind(self.to.name())
        .bind(self.to.blocked_from_name())
        .bind(name_of(&self.request.actor)?)
        .bind(sqlx::types::Json(&self.request.cause))
        .bind(&self.request.idempotency_key)
        .fetch_one(&mut **tx)
        .await;
        inserted
            .map_err(|e| insert_error(e, self.request))?
            .into_event()
    }

    async fn upsert_current(&self, tx: &mut Tx<'_>) -> Result<(), StoreError> {
        sqlx::query(
            "insert into current_state (project, kind, key, component, epic_key, state, \
             blocked_from, seq) values ($1, $2, $3, $4, $5, $6, $7, $8) \
             on conflict (project, kind, key) do update \
             set state = excluded.state, blocked_from = excluded.blocked_from, seq = excluded.seq",
        )
        .bind(&self.request.item.project)
        .bind(self.kind)
        .bind(&self.request.item.key)
        .bind(self.component)
        .bind(self.epic)
        .bind(self.to.name())
        .bind(self.to.blocked_from_name())
        .bind(self.seq)
        .execute(&mut **tx)
        .await?;
        Ok(())
    }
}

impl StateStore {
    /// Applies a move: the stored event when the idempotency key was used for the same move, else
    /// a new event, the updated current state and a `loom_state` notification (sent on commit).
    ///
    /// # Errors
    /// [`StoreError::KindMismatch`], [`StoreError::IdempotencyMismatch`],
    /// [`StoreError::UnknownEpic`], [`StoreError::Illegal`], [`StoreError::Conflict`] when a
    /// concurrent move won, and database errors. Nothing is stored on an error.
    pub async fn apply(&self, request: &MoveRequest) -> Result<StoredEvent, StoreError> {
        let item = &request.item;
        if item.kind != request.to.kind() {
            return Err(StoreError::KindMismatch {
                key: item.key.clone(),
            });
        }
        let kind = name_of(&item.kind)?;
        #[cfg(feature = "failpoints")]
        fail::fail_point!("store.apply.before");
        let mut tx = self.pool.begin().await?;

        // 1. The idempotency key (checked again once the lock is held, step 2).
        if let Some(event) = replay(&mut tx, request).await? {
            return Ok(event);
        }

        // 2. Lock the item's row; none means "not seen yet".
        let row: Option<CurrentRow> = sqlx::query_as(&format!(
            "select {CURRENT_COLUMNS} from current_state \
             where project = $1 and kind = $2 and key = $3 for update"
        ))
        .bind(&item.project)
        .bind(&kind)
        .bind(&item.key)
        .fetch_optional(&mut *tx)
        .await?;
        // The same key may have won the lock before us. A statement after the lock sees its
        // committed event (READ COMMITTED), which the first check could not.
        if row.is_some()
            && let Some(event) = replay(&mut tx, request).await?
        {
            return Ok(event);
        }
        let from = row.as_ref().map(CurrentRow::status).transpose()?;
        // The identity of an item is fixed by its first event (R-f).
        match &row {
            None => require_epic(&mut tx, item).await?,
            Some(r) if r.identity() != (item.component.clone(), item.epic.clone()) => {
                return Err(StoreError::IdentityMismatch {
                    key: item.key.clone(),
                });
            }
            Some(_) => {}
        }
        let (component, epic) = (item.component.clone(), item.epic.clone());

        // 3. The transition rule.
        let to = request.to.next(from)?;

        // 4. Event, current state, notification.
        let write = Write {
            request,
            kind: &kind,
            seq: row.as_ref().map_or(1, |r| r.seq + 1),
            component: &component,
            epic: epic.as_deref(),
            from,
            to,
        };
        let event = write.insert_event(&mut tx).await?;
        #[cfg(feature = "failpoints")]
        fail::fail_point!("store.apply.inserted");
        write.upsert_current(&mut tx).await?;
        sqlx::query("select pg_notify('loom_state', $1)")
            .bind(&item.project)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        #[cfg(feature = "failpoints")]
        fail::fail_point!("store.apply.committed");
        let (project, key) = (&item.project, &item.key);
        let (from, to) = (from.map(ItemStatus::name), to.name());
        let actor = request.actor;
        tracing::info!(%project, item = %key, from, to, ?actor, "state move applied");
        Ok(event)
    }
}
