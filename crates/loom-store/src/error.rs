//! The error of this crate.

/// What can go wrong in the store.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// A database call failed.
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
    /// Running the migrations failed.
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// A test database could not be set up.
    #[error("{0}")]
    Testing(String),
    /// The move is not allowed by the state machine of the item's kind.
    #[error(transparent)]
    Illegal(#[from] loom_core::state::IllegalTransition),
    /// The item's kind and the kind of the target state differ.
    #[error("the kind of {key} and of its target state differ")]
    KindMismatch {
        /// The item's key.
        key: String,
    },
    /// The idempotency key was used before for another move.
    #[error("idempotency key {key} was used for another move")]
    IdempotencyMismatch {
        /// The idempotency key.
        key: String,
    },
    /// The request names another component or epic than the item's first event did.
    #[error("the component or epic of {key} differs from its first event")]
    IdentityMismatch {
        /// The item's key.
        key: String,
    },
    /// Another move of the same item won the race; ask again.
    #[error("another move of {key} was applied at the same time")]
    Conflict {
        /// The key of the item (or the idempotency key that raced).
        key: String,
    },
    /// A story names an epic that has no state in that project and component.
    #[error("epic {epic} of component {component} in project {project} has no state yet")]
    UnknownEpic {
        /// The project.
        project: String,
        /// The component.
        component: String,
        /// The epic key.
        epic: String,
    },
    /// A stored row holds something this Loom does not know.
    #[error("{item} is corrupt: {detail}")]
    Corrupt {
        /// The item, as `project/kind/key`.
        item: String,
        /// What is wrong.
        detail: String,
    },
    /// An item's current state differs from the fold of its events.
    #[error("{item} diverged: {detail}")]
    Diverged {
        /// The item, as `project/kind/key`.
        item: String,
        /// What differs.
        detail: String,
    },
    /// The component already has an open compliance story of that kind.
    #[error("component {component} of project {project} already has an open {kind} story")]
    StoryOpen {
        /// The project.
        project: String,
        /// The component.
        component: String,
        /// The story kind.
        kind: String,
    },
    /// No such compliance story, or it is not in the state the call needs.
    #[error("compliance story {id} does not exist or is in the wrong state")]
    NoSuchStory {
        /// The story's id.
        id: i64,
    },
    /// A stage of a run was to be stored, and the run has no record.
    #[error("run {run} has no record")]
    NoSuchRun {
        /// The run.
        run: loom_core::run::RunId,
    },
    /// A run was to be closed, and it has not ended.
    #[error("run {run} has not ended")]
    NotEnded {
        /// The run.
        run: loom_core::run::RunId,
    },
    /// A value could not be turned into JSON.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}
