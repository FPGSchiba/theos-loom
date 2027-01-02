//! The runs this process works on (spec P05 §11.7). A run is in the set before its record is written and
//! leaves it after its end is stored. So whoever reads the open records first and the set after that
//! finds every run that works here in both, and may end a record that is in the first only, as long as
//! it has no end by then (`RunStore::cut_off`).

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use loom_core::run::RunId;

/// The set.
#[derive(Debug, Clone, Default)]
pub(super) struct Running(Arc<Mutex<HashSet<RunId>>>);

/// Takes a run out of the set when it goes, however that comes about.
#[derive(Debug)]
pub(super) struct Leaving {
    running: Running,
    run: RunId,
}

impl Running {
    fn set(&self) -> MutexGuard<'_, HashSet<RunId>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The run is about to be recorded.
    pub(super) fn enter(&self, run: RunId) {
        self.set().insert(run);
    }

    /// What lets `run` leave, whether it has entered yet or not.
    pub(super) fn leaving(&self, run: RunId) -> Leaving {
        Leaving {
            running: self.clone(),
            run,
        }
    }

    /// The runs in it now.
    pub(super) fn now(&self) -> HashSet<RunId> {
        self.set().clone()
    }
}

impl Drop for Leaving {
    fn drop(&mut self) {
        self.running.set().remove(&self.run);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_run_is_in_the_set_from_its_entry_until_its_guard_goes() {
        let running = Running::default();
        let (run, other) = (RunId::new(), RunId::new());
        running.enter(other);
        let leaving = running.leaving(run);
        assert_eq!(running.now(), HashSet::from([other]));
        running.enter(run);
        assert_eq!(running.now(), HashSet::from([run, other]));
        drop(leaving);
        assert_eq!(running.now(), HashSet::from([other]));
    }
}
