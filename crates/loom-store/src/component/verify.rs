//! Rebuilding a component's status from its events and checking the current status against it.

use std::collections::BTreeMap;

use loom_core::component::ComponentStatus;
use sqlx::types::Json;

use super::ComponentStore;
use super::apply::{change_of, next};
use super::read::{STATE_COLUMNS, StateRow};
use crate::StoreError;

/// An event as `verify` reads it: component, seq, kind, cause, status after.
type EventTuple = (
    String,
    i32,
    String,
    serde_json::Value,
    Json<ComponentStatus>,
);

impl ComponentStore {
    /// Checks every component of a project: its current status and `seq` must equal the fold of
    /// its events, and every event's stored status the fold up to it. Everything is read in one
    /// read-only `REPEATABLE READ` transaction, so a concurrent change cannot show up as a
    /// difference.
    ///
    /// # Errors
    /// [`StoreError::Diverged`] for the first difference, [`StoreError::Corrupt`] for an
    /// unreadable event; database errors.
    pub async fn verify(&self, project: &str) -> Result<(), StoreError> {
        let result = self.verify_inner(project).await;
        if let Err(e @ (StoreError::Diverged { .. } | StoreError::Corrupt { .. })) = &result {
            tracing::error!(error = %e, "component verification failed");
        }
        result
    }

    async fn verify_inner(&self, project: &str) -> Result<(), StoreError> {
        let mut tx = self.pool.begin().await?;
        sqlx::query("set transaction isolation level repeatable read read only")
            .execute(&mut *tx)
            .await?;
        let events: Vec<EventTuple> = sqlx::query_as(
            "select component, seq, kind, cause, status from component_events \
             where project = $1 order by component, seq",
        )
        .bind(project)
        .fetch_all(&mut *tx)
        .await?;
        let current: Vec<StateRow> = sqlx::query_as(&format!(
            "select {STATE_COLUMNS} from component_state where project = $1"
        ))
        .bind(project)
        .fetch_all(&mut *tx)
        .await?;

        // component -> (status, seq) of the fold.
        let mut folded: BTreeMap<String, (ComponentStatus, i32)> = BTreeMap::new();
        for (component, seq, kind, cause, stored) in events {
            let diverged = |detail: String| StoreError::Diverged {
                item: format!("{project}/{component}"),
                detail,
            };
            let change = change_of(project, &component, &kind, cause)?;
            let (before, last) = folded
                .remove(&component)
                .unwrap_or((ComponentStatus::Active, 0));
            if seq != last + 1 {
                return Err(diverged(format!("event seq {seq} follows {last}")));
            }
            let status = next(before, &change);
            if status != stored.0 {
                return Err(diverged(format!(
                    "event {seq} stores {:?}, the fold gives {status:?}",
                    stored.0
                )));
            }
            folded.insert(component, (status, seq));
        }
        for row in current {
            let diverged = |detail: String| StoreError::Diverged {
                item: format!("{project}/{}", row.component),
                detail,
            };
            match folded.remove(&row.component) {
                None => return Err(diverged("current status without events".to_owned())),
                Some((status, seq)) if status != row.status.0 || seq != row.seq => {
                    return Err(diverged(format!(
                        "current {:?} at seq {}, events give {status:?} at seq {seq}",
                        row.status.0, row.seq
                    )));
                }
                Some(_) => {}
            }
        }
        if let Some((component, _)) = folded.into_iter().next() {
            return Err(StoreError::Diverged {
                item: format!("{project}/{component}"),
                detail: "events without a current status".to_owned(),
            });
        }
        Ok(())
    }
}
