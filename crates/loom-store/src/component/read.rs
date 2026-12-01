//! Reading a component's status, and the row mapping of `component_state`.

use loom_core::component::{ComponentRef, ComponentSnapshot, ComponentStatus};
use sqlx::types::Json;

use super::ComponentStore;
use crate::StoreError;

/// A row of `component_state`.
#[derive(Debug, sqlx::FromRow)]
pub(super) struct StateRow {
    pub(super) component: String,
    pub(super) status: Json<ComponentStatus>,
    pub(super) seq: i32,
}

/// Every column of `component_state` that [`StateRow`] reads.
pub(super) const STATE_COLUMNS: &str = "component, status, seq";

impl ComponentStore {
    /// The status of a component; `Active` when it has no events.
    ///
    /// # Errors
    /// Database errors; an unreadable stored status is a decode error.
    pub async fn status(&self, component: &ComponentRef) -> Result<ComponentStatus, StoreError> {
        let row: Option<(Json<ComponentStatus>,)> = sqlx::query_as(
            "select status from component_state where project = $1 and component = $2",
        )
        .bind(&component.project)
        .bind(&component.component)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map_or(ComponentStatus::Active, |(s,)| s.0))
    }

    /// Every component of a project that has events, ordered by name.
    ///
    /// # Errors
    /// Database errors.
    pub async fn snapshot(&self, project: &str) -> Result<Vec<ComponentSnapshot>, StoreError> {
        let rows: Vec<StateRow> = sqlx::query_as(&format!(
            "select {STATE_COLUMNS} from component_state where project = $1 order by component"
        ))
        .bind(project)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| ComponentSnapshot {
                component: ComponentRef {
                    project: project.to_owned(),
                    component: r.component,
                },
                status: r.status.0,
            })
            .collect())
    }
}
