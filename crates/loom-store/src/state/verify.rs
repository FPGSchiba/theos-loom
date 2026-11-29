//! Rebuilding an item from its events and checking the current state against it.

use loom_core::state::{ItemKind, ItemStatus};

use super::rows::{CURRENT_COLUMNS, CurrentRow, kind_from};
use super::{StateStore, Target};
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
        let mut status = None;
        for event in self.events(project, kind, key).await? {
            status = Some(target_of(event.to).next(status)?);
        }
        Ok(status)
    }

    /// Checks every item of every project: its current state and `seq` must equal the fold of
    /// its events.
    ///
    /// # Errors
    /// [`StoreError::Diverged`] for the first difference, [`StoreError::Corrupt`] for an
    /// unreadable row; database errors.
    pub async fn verify(&self) -> Result<(), StoreError> {
        let items: Vec<(String, String, String)> = sqlx::query_as(
            "select project, kind, key from state_events \
             union select project, kind, key from current_state order by 1, 2, 3",
        )
        .fetch_all(&self.pool)
        .await?;
        for (project, kind_name, key) in items {
            let item = format!("{project}/{kind_name}/{key}");
            let diverged = |detail: String| StoreError::Diverged {
                item: item.clone(),
                detail,
            };
            let kind = kind_from(&project, &kind_name, &key)?;
            let row: Option<CurrentRow> = sqlx::query_as(&format!(
                "select {CURRENT_COLUMNS} from current_state \
                 where project = $1 and kind = $2 and key = $3"
            ))
            .bind(&project)
            .bind(&kind_name)
            .bind(&key)
            .fetch_optional(&self.pool)
            .await?;
            let events = self.events(&project, kind, &key).await?;
            let rebuilt = self
                .rebuild(&project, kind, &key)
                .await
                .map_err(|e| match e {
                    StoreError::Illegal(i) => diverged(format!("events break the rules: {i}")),
                    other => other,
                })?;
            let (stored, seq) = match &row {
                Some(r) => (Some(r.status()?), Some(r.seq)),
                None => (None, None),
            };
            let expected_seq = i32::try_from(events.len()).ok();
            if stored != rebuilt {
                return Err(diverged(format!(
                    "current {stored:?}, events give {rebuilt:?}"
                )));
            }
            if seq != expected_seq {
                return Err(diverged(format!("seq {seq:?}, {} events", events.len())));
            }
        }
        Ok(())
    }
}
