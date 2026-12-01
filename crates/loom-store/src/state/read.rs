//! Reading the current state and the events of one item.

use loom_core::state::{ItemKind, ItemSnapshot};

use super::rows::{CURRENT_COLUMNS, CurrentRow, EVENT_COLUMNS, EventRow, name_of};
use super::{StateStore, StoredEvent};
use crate::StoreError;

impl StateStore {
    /// The current status of an item; `None` when it was never seen.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for a row this Loom does not understand; database errors.
    pub async fn current(
        &self,
        project: &str,
        kind: ItemKind,
        key: &str,
    ) -> Result<Option<ItemSnapshot>, StoreError> {
        let row: Option<CurrentRow> = sqlx::query_as(&format!(
            "select {CURRENT_COLUMNS} from current_state \
             where project = $1 and kind = $2 and key = $3"
        ))
        .bind(project)
        .bind(name_of(&kind)?)
        .bind(key)
        .fetch_optional(&self.pool)
        .await?;
        row.map(CurrentRow::into_snapshot).transpose()
    }

    /// The events of an item, in `seq` order.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for a row this Loom does not understand; database errors.
    pub async fn events(
        &self,
        project: &str,
        kind: ItemKind,
        key: &str,
    ) -> Result<Vec<StoredEvent>, StoreError> {
        let rows: Vec<EventRow> = sqlx::query_as(&format!(
            "select {EVENT_COLUMNS} from state_events \
             where project = $1 and kind = $2 and key = $3 order by seq"
        ))
        .bind(project)
        .bind(name_of(&kind)?)
        .bind(key)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(EventRow::into_event).collect()
    }

    /// Every item of a project, ordered by kind, then key.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for a row this Loom does not understand; database errors.
    pub async fn snapshot(&self, project: &str) -> Result<Vec<ItemSnapshot>, StoreError> {
        let rows: Vec<CurrentRow> = sqlx::query_as(&format!(
            "select {CURRENT_COLUMNS} from current_state where project = $1 order by kind, key"
        ))
        .bind(project)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(CurrentRow::into_snapshot).collect()
    }
}
