//! The state of epics and stories in PostgreSQL: moves are events, applied in one transaction.

mod apply;
#[cfg(feature = "failpoints")]
mod crash_points;
mod listen;
mod read;
mod rows;
mod verify;

#[cfg(feature = "failpoints")]
pub use crash_points::CRASH_POINTS;
pub use listen::StateListener;
use loom_core::state::{Actor, Cause, EpicState, ItemRef, ItemStatus, StoryState};
pub(crate) use rows::{name_of, parse_name};
use sqlx::PgPool;
use time::OffsetDateTime;

/// The state a move asks for, by kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// An epic's target state.
    Epic(EpicState),
    /// A story's target state.
    Story(StoryState),
}

/// A request to move an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoveRequest {
    /// The item; its identity is fixed by its first event.
    pub item: ItemRef,
    /// The state to move to.
    pub to: Target,
    /// Who asks.
    pub actor: Actor,
    /// Why.
    pub cause: Cause,
    /// Unique in the project; asking again with the same key and move returns the stored event.
    pub idempotency_key: String,
}

/// An applied move, as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredEvent {
    /// Database id.
    pub id: i64,
    /// The item.
    pub item: ItemRef,
    /// 1 for the item's first event, +1 per move.
    pub seq: i32,
    /// The status before; `None` on the first event.
    pub from: Option<ItemStatus>,
    /// The status after.
    pub to: ItemStatus,
    /// Who moved it.
    pub actor: Actor,
    /// Why.
    pub cause: Cause,
    /// The request's idempotency key.
    pub idempotency_key: String,
    /// When the move was stored: the transaction's time (`now()`).
    pub at: OffsetDateTime,
}

/// The state store on PostgreSQL.
#[derive(Debug, Clone)]
pub struct StateStore {
    pool: PgPool,
}

impl StateStore {
    /// A store on `pool`; the migrations must have run.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}
