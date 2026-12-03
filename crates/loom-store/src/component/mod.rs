//! Component pauses and compliance stories in PostgreSQL (spec P06 §5.7, §5.9).
//!
//! A pause or clear is an event, applied in one transaction with the current status and a
//! `loom_state` notification, like P02's moves. Compliance stories are plain records.

mod apply;
mod read;
mod stories;
mod verify;

use std::collections::BTreeSet;

use loom_core::component::{ComponentRef, PauseCause, PauseKind, StoryKind};
use loom_core::state::Actor;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use time::OffsetDateTime;

/// A change of a component's pauses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PauseChange {
    /// Adds the cause, replacing one of the same kind.
    Pause(PauseCause),
    /// Removes the cause of that kind.
    Clear(PauseKind),
}

/// A request to change a component's pauses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PauseRequest {
    /// The component.
    pub component: ComponentRef,
    /// The change.
    pub change: PauseChange,
    /// Who asks.
    pub actor: Actor,
    /// Unique in the project; asking again with the same key and change returns the stored result.
    pub idempotency_key: String,
}

/// How a compliance story ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StoryClose {
    /// The audit passed.
    Passed,
    /// The story reached a final state.
    Final,
    /// The story was dropped.
    Dropped,
}

/// A compliance story to record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewComplianceStory {
    /// The component it repairs.
    pub component: ComponentRef,
    /// Files or settings.
    pub kind: StoryKind,
    /// The story key.
    pub key: String,
    /// The failing rules it lists.
    pub rules: BTreeSet<String>,
    /// The story file's text.
    pub text: String,
}

/// A recorded compliance story.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComplianceStory {
    /// Database id.
    pub id: i64,
    /// The component.
    pub component: ComponentRef,
    /// Files or settings.
    pub kind: StoryKind,
    /// The story key.
    pub key: String,
    /// The failing rules.
    pub rules: BTreeSet<String>,
    /// The story file's text.
    pub text: String,
    /// Where Loom pushed it; `None` until pushed.
    pub path: Option<String>,
    /// The blob id Loom pushed; `None` until pushed.
    pub blob: Option<String>,
    /// When it was pushed.
    pub pushed_at: Option<OffsetDateTime>,
    /// How it ended; `None` while open.
    pub closed: Option<StoryClose>,
    /// Whether git needs nothing more of the story: Loom set `status: dropped` in git, or the
    /// story was closed as passed without ever reaching git.
    pub dropped_in_git: bool,
}

/// The component store on PostgreSQL.
#[derive(Debug, Clone)]
pub struct ComponentStore {
    pool: PgPool,
}

impl ComponentStore {
    /// A store on `pool`; the migrations must have run.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}
