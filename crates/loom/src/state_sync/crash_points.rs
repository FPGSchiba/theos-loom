//! The named crash points of a mirror flush (spec P02 §5.7).
//!
//! Same pattern as the store's: `#[cfg(feature = "failpoints")] fail::fail_point!("name");` at a
//! lasting step, compiled in only for tests. A flush that retries or waits out the interval hits
//! `sync.fetched` and `sync.reset` more than once.

/// Every crash point of [`StateSync::flush`](super::StateSync::flush), in the order they are hit.
pub const CRASH_POINTS: &[&str] = &[
    "sync.fetched",
    "sync.reset",
    "sync.written",
    "sync.staged",
    "sync.committed",
    "sync.pushed",
];
