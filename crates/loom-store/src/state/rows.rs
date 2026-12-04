//! The one mapping between database rows and the state types.

use loom_core::state::{
    Actor, Cause, EpicState, EpicStatus, ItemKind, ItemRef, ItemSnapshot, ItemStatus, StoryState,
    StoryStatus,
};
use serde::de::DeserializeOwned;
use serde_json::Value;
use sqlx::types::Json;
use time::OffsetDateTime;

use super::StoredEvent;
use crate::StoreError;

/// Every column of `state_events` that [`EventRow`] reads.
pub(super) const EVENT_COLUMNS: &str = "id, project, kind, key, seq, component, epic_key, \
    from_state, from_blocked_from, to_state, blocked_from, actor, cause, idempotency_key, at";

/// Every column of `current_state`.
pub(super) const CURRENT_COLUMNS: &str =
    "project, kind, key, component, epic_key, state, blocked_from, seq";

/// The text of a unit enum variant as serde names it (kebab-case).
pub(crate) fn name_of<T: serde::Serialize>(value: &T) -> Result<String, StoreError> {
    match serde_json::to_value(value)? {
        Value::String(name) => Ok(name),
        other => Err(StoreError::Corrupt {
            item: String::new(),
            detail: format!("{other} has no plain name"),
        }),
    }
}

/// Parses a stored name; `None` when this Loom does not know it.
pub(crate) fn parse_name<T: DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(Value::String(name.to_owned())).ok()
}

/// A row of `state_events`.
#[derive(Debug, sqlx::FromRow)]
pub(super) struct EventRow {
    id: i64,
    project: String,
    kind: String,
    key: String,
    seq: i32,
    component: String,
    epic_key: Option<String>,
    from_state: Option<String>,
    from_blocked_from: Option<String>,
    to_state: String,
    blocked_from: Option<String>,
    actor: String,
    cause: Json<Cause>,
    idempotency_key: String,
    at: OffsetDateTime,
}

/// A row of `current_state`.
#[derive(Debug, sqlx::FromRow)]
pub(super) struct CurrentRow {
    project: String,
    kind: String,
    key: String,
    component: String,
    epic_key: Option<String>,
    state: String,
    blocked_from: Option<String>,
    pub(super) seq: i32,
}

fn corrupt(project: &str, kind: &str, key: &str, detail: String) -> StoreError {
    StoreError::Corrupt {
        item: format!("{project}/{kind}/{key}"),
        detail,
    }
}

/// Builds a status from stored names; the error is what is wrong.
fn status_from(
    kind: ItemKind,
    state: &str,
    blocked_from: Option<&str>,
) -> Result<ItemStatus, String> {
    let bad = || format!("unknown state {state:?} (blocked from {blocked_from:?})");
    match kind {
        ItemKind::Epic => {
            let state: EpicState = parse_name(state).ok_or_else(bad)?;
            let from = blocked_from
                .map(|n| parse_name::<EpicState>(n).ok_or_else(bad))
                .transpose()?;
            EpicStatus::from_parts(state, from)
                .map(ItemStatus::Epic)
                .ok_or_else(bad)
        }
        ItemKind::Story => {
            let state: StoryState = parse_name(state).ok_or_else(bad)?;
            let from = blocked_from
                .map(|n| parse_name::<StoryState>(n).ok_or_else(bad))
                .transpose()?;
            StoryStatus::from_parts(state, from)
                .map(ItemStatus::Story)
                .ok_or_else(bad)
        }
    }
}

pub(super) fn kind_from(project: &str, kind: &str, key: &str) -> Result<ItemKind, StoreError> {
    parse_name(kind).ok_or_else(|| corrupt(project, kind, key, format!("unknown kind {kind:?}")))
}

impl CurrentRow {
    /// The identity to keep for later moves (R-f): component and epic key.
    pub(super) fn identity(&self) -> (String, Option<String>) {
        (self.component.clone(), self.epic_key.clone())
    }

    /// The plain name of the state the row says the item was blocked from.
    pub(super) fn blocked_from(&self) -> Option<&str> {
        self.blocked_from.as_deref()
    }

    /// The status of the row.
    pub(super) fn status(&self) -> Result<ItemStatus, StoreError> {
        let kind = kind_from(&self.project, &self.kind, &self.key)?;
        status_from(kind, &self.state, self.blocked_from.as_deref())
            .map_err(|d| corrupt(&self.project, &self.kind, &self.key, d))
    }

    /// The item and its status.
    pub(super) fn into_snapshot(self) -> Result<ItemSnapshot, StoreError> {
        let status = self.status()?;
        Ok(ItemSnapshot {
            item: ItemRef {
                project: self.project,
                kind: status.kind(),
                key: self.key,
                component: self.component,
                epic: self.epic_key,
            },
            status,
        })
    }
}

impl EventRow {
    /// The stored event.
    pub(super) fn into_event(self) -> Result<StoredEvent, StoreError> {
        let (p, k, key) = (&self.project, &self.kind, &self.key);
        let kind = kind_from(p, k, key)?;
        let to = status_from(kind, &self.to_state, self.blocked_from.as_deref())
            .map_err(|d| corrupt(p, k, key, d))?;
        let from = self
            .from_state
            .as_deref()
            .map(|s| status_from(kind, s, self.from_blocked_from.as_deref()))
            .transpose()
            .map_err(|d| corrupt(p, k, key, d))?;
        let actor: Actor = parse_name(&self.actor)
            .ok_or_else(|| corrupt(p, k, key, format!("unknown actor {:?}", self.actor)))?;
        Ok(StoredEvent {
            id: self.id,
            item: ItemRef {
                project: self.project,
                kind,
                key: self.key,
                component: self.component,
                epic: self.epic_key,
            },
            seq: self.seq,
            from,
            to,
            actor,
            cause: self.cause.0,
            idempotency_key: self.idempotency_key,
            at: self.at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-02.2
    #[test]
    fn a_value_without_a_plain_name_is_corrupt() {
        assert_eq!(name_of(&ItemKind::Epic).unwrap(), "epic");
        let err = name_of(&5).unwrap_err();
        assert!(
            matches!(&err, StoreError::Corrupt { detail, .. } if detail.contains("no plain name")),
            "{err:?}"
        );
    }
}
