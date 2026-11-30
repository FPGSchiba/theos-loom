//! Rebuilding an item from its events and checking the current state against it.

use loom_core::state::{IllegalTransition, ItemKind, ItemStatus};

use sqlx::{Postgres, Transaction};

use super::rows::{CURRENT_COLUMNS, CurrentRow, EVENT_COLUMNS, EventRow, kind_from};
use super::{StateStore, StoredEvent, Target};
use crate::StoreError;

/// The move that leads to `status`.
fn target_of(status: ItemStatus) -> Target {
    match status {
        ItemStatus::Epic(s) => Target::Epic(s.state()),
        ItemStatus::Story(s) => Target::Story(s.state()),
    }
}

impl StateStore {
    /// The status of an item as the fold of its events; `None` when it has none.
    ///
    /// # Errors
    /// [`StoreError::Illegal`] when the events break the transition rules,
    /// [`StoreError::Corrupt`] for an unreadable row; database errors.
    pub async fn rebuild(
        &self,
        project: &str,
        kind: ItemKind,
        key: &str,
    ) -> Result<Option<ItemStatus>, StoreError> {
        Ok(fold(&self.events(project, kind, key).await?)?)
    }

    /// Checks every item of every project: its current state, `seq`, blocked-from and identity must equal the fold of
    /// its events. Everything is read in one read-only `REPEATABLE READ` transaction, so a
    /// concurrent move cannot show up as a difference.
    ///
    /// # Errors
    /// [`StoreError::Diverged`] for the first difference, [`StoreError::Corrupt`] for an
    /// unreadable row; database errors.
    pub async fn verify(&self) -> Result<(), StoreError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("set transaction isolation level repeatable read read only")
            .execute(&mut *tx)
            .await?;
        let result = verify_all(&mut tx).await;
        if let Err(e @ (StoreError::Diverged { .. } | StoreError::Corrupt { .. })) = &result {
            tracing::error!(error = %e, "state verification failed");
        }
        result
    }
}

/// Folds events through the transition rules, starting from nothing.
fn fold(events: &[StoredEvent]) -> Result<Option<ItemStatus>, IllegalTransition> {
    let mut status = None;
    for event in events {
        status = Some(target_of(event.to).next(status)?);
    }
    Ok(status)
}

async fn verify_all(tx: &mut Transaction<'_, Postgres>) -> Result<(), StoreError> {
    let items: Vec<(String, String, String)> = sqlx::query_as(
        "select project, kind, key from state_events          union select project, kind, key from current_state order by 1, 2, 3",
    )
    .fetch_all(&mut **tx)
    .await?;
    for (project, kind_name, key) in items {
        let item = format!("{project}/{kind_name}/{key}");
        let diverged = |detail: String| StoreError::Diverged {
            item: item.clone(),
            detail,
        };
        kind_from(&project, &kind_name, &key)?;
        let row: Option<CurrentRow> = sqlx::query_as(&format!(
            "select {CURRENT_COLUMNS} from current_state              where project = $1 and kind = $2 and key = $3"
        ))
        .bind(&project)
        .bind(&kind_name)
        .bind(&key)
        .fetch_optional(&mut **tx)
        .await?;
        let rows: Vec<EventRow> = sqlx::query_as(&format!(
            "select {EVENT_COLUMNS} from state_events              where project = $1 and kind = $2 and key = $3 order by seq"
        ))
        .bind(&project)
        .bind(&kind_name)
        .bind(&key)
        .fetch_all(&mut **tx)
        .await?;
        let events = rows
            .into_iter()
            .map(EventRow::into_event)
            .collect::<Result<Vec<_>, _>>()?;
        let rebuilt =
            fold(&events).map_err(|e| diverged(format!("events break the rules: {e}")))?;
        let (stored, seq) = match &row {
            Some(r) => (Some(r.status()?), Some(r.seq)),
            None => (None, None),
        };
        if stored != rebuilt {
            return Err(diverged(format!(
                "current {stored:?}, events give {rebuilt:?}"
            )));
        }
        // The identity comes from the first event (R-f), the blocked-from from the last.
        if let (Some(r), Some(first), Some(last)) = (&row, events.first(), events.last()) {
            let expected = (first.item.component.clone(), first.item.epic.clone());
            if r.identity() != expected {
                return Err(diverged(format!(
                    "identity {:?}, first event gives {expected:?}",
                    r.identity()
                )));
            }
            let expected = last.to.blocked_from_name();
            if r.blocked_from() != expected {
                return Err(diverged(format!(
                    "blocked from {:?}, last event gives {expected:?}",
                    r.blocked_from()
                )));
            }
        }
        if seq != i32::try_from(events.len()).ok() {
            return Err(diverged(format!("seq {seq:?}, {} events", events.len())));
        }
    }
    Ok(())
}
