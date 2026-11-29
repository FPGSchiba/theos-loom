//! The named crash points of a store move (spec P02 §5.7).
//!
//! A crash point is `#[cfg(feature = "failpoints")] fail::fail_point!("name");` at a lasting step.
//! Without the feature the line is not compiled and `fail` is not a dependency; a test turns the
//! feature on through the dev-dependency of the `loom` crate on itself and then configures a point
//! by name, for example to abort the process there.

/// Every crash point of [`StateStore::apply`](super::StateStore::apply), in the order they are hit.
pub const CRASH_POINTS: &[&str] = &[
    "store.apply.before",
    "store.apply.inserted",
    "store.apply.committed",
];
