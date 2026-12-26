//! How long a finish step may fail in the same way before its item is blocked.
//!
//! A step that fails is asked for again on the next pass, which is right for a remote that is down
//! and wrong for a cause that stays: without an end the item would sit in its working state for
//! ever, and nobody would be told. The failures are counted in this server only: a restart loses
//! the run's capture with them, and the run is then interrupted, which has its own bound.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use loom_core::run::RunId;

/// The finishes that fail, by their run.
#[derive(Debug)]
pub(super) struct Patience {
    /// How long the same failure may last.
    limit: Duration,
    /// What each finish last failed with, and since when.
    failing: Mutex<HashMap<RunId, (String, Instant)>>,
}

impl Patience {
    /// A finish may fail in the same way for `limit`.
    pub(super) fn new(limit: Duration) -> Self {
        Self {
            limit,
            failing: Mutex::default(),
        }
    }

    /// Notes that the finish of `run` failed with `error` now; whether it has failed with just that
    /// for the whole limit, more than once.
    pub(super) fn is_over(&self, run: RunId, error: &str, now: Instant) -> bool {
        let mut failing = self.failing.lock().unwrap_or_else(PoisonError::into_inner);
        match failing.get(&run) {
            Some((same, since)) if same == error => {
                now.saturating_duration_since(*since) >= self.limit
            }
            _ => {
                failing.insert(run, (error.to_owned(), now));
                false
            }
        }
    }

    /// Forgets `run`: its finish is done, or given up.
    pub(super) fn forget(&self, run: RunId) {
        self.failing
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&run);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_failure_for_the_whole_limit_uses_it_up() {
        let patience = Patience::new(Duration::from_secs(60));
        let (run, start) = (RunId::new(), Instant::now());
        let after = |secs| start + Duration::from_secs(secs);
        assert!(!patience.is_over(run, "refused", start));
        assert!(!patience.is_over(run, "refused", after(59)));
        assert!(patience.is_over(run, "refused", after(60)));
        // Another failure starts again, and so does a run whose finish was done.
        assert!(!patience.is_over(run, "timed out", after(61)));
        assert!(!patience.is_over(run, "timed out", after(100)));
        patience.forget(run);
        assert!(!patience.is_over(run, "timed out", after(200)));
        // The first failure is never the last one, whatever the limit.
        let none = Patience::new(Duration::ZERO);
        assert!(!none.is_over(run, "refused", start));
        assert!(none.is_over(run, "refused", start));
    }
}
