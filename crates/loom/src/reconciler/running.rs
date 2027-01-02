//! What runs here, and what has run (spec P05 §11.7): the slots that are taken, the open records that
//! nobody works on, and the ended runs that nobody needs.

use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, PoisonError};

use loom_core::run::RunId;
use loom_store::StoreError;

use super::PollSource;
use super::flight::Key;
use super::recovery;
use super::stopping::Stopping;
use crate::step::StepDeps;

/// How many slots are taken: one for each run that the driver works on, and one for each step that
/// starts a run and has none there yet, or whose run ended before its end was stored. `starting` is read
/// before `here`, so a run that begins in between counts twice rather than not at all.
pub(super) fn slots_taken(starting: &[Option<RunId>], here: &HashSet<RunId>) -> usize {
    let coming = starting
        .iter()
        .filter(|run| run.is_none_or(|run| !here.contains(&run)));
    here.len() + coming.count()
}

/// Ends every open record that the driver does not work on as interrupted: the run is over, whatever
/// became of its end. The records are read first and the driver's set after them, and a record that got
/// its end meanwhile keeps it, so a run that works here is never ended.
pub(super) async fn cut_off(deps: &StepDeps) -> Result<(), StoreError> {
    let open = deps.stores.runs.open().await?;
    let here = deps.driver.running();
    for run in open.iter().filter(|run| !here.contains(&run.id)) {
        if deps.stores.runs.cut_off(run.id).await? {
            tracing::warn!(run = %run.id, item = %run.key, "nobody works on the run; it is ended as interrupted");
        }
    }
    Ok(())
}

/// Closes the ended runs that nobody needs and nobody closed, and removes their data: their item moved
/// on without finishing them (an epic edited after its slicing blocked), or their container did not stop
/// at once. It may take some seconds to find out that one still does not.
#[derive(Debug, Default)]
pub(super) struct Closing {
    /// The runs that could not be closed; each is told once.
    stuck: Mutex<HashSet<RunId>>,
}

impl Closing {
    fn stuck(&self) -> MutexGuard<'_, HashSet<RunId>> {
        self.stuck.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Closes what is over, but for the run of an item that has a step `in_flight`: that is the step's to
    /// close. One that could not be closed is tried again only when the pass polls, and a shutdown waits
    /// for none of them.
    pub(super) async fn close(
        &self,
        deps: &StepDeps,
        in_flight: &HashSet<Key>,
        source: PollSource,
        stopping: &Stopping,
    ) -> Result<(), StoreError> {
        let over = recovery::over(&deps.stores.runs).await?;
        self.stuck()
            .retain(|id| over.iter().any(|run| run.id == *id));
        for run in over {
            let known = self.stuck().contains(&run.id);
            if in_flight.contains(&(run.kind, run.key.clone()))
                || (known && source == PollSource::Last)
            {
                continue;
            }
            if !known {
                tracing::info!(run = %run.id, item = %run.key, "nothing is left to do for the run; it is closed");
            }
            let closed = tokio::select! {
                biased;
                () = stopping.on() => return Ok(()),
                closed = deps.driver.discard(&run) => closed,
            };
            if let Err(error) = closed
                && self.stuck().insert(run.id)
            {
                tracing::warn!(%error, run = %run.id, "the run is not closed; each poll tries again");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-05.4
    #[test]
    fn a_slot_is_taken_by_a_run_that_works_here_and_by_one_that_is_to_come() {
        let (one, two) = (RunId::new(), RunId::new());
        let here = HashSet::from([one]);
        assert_eq!(slots_taken(&[], &HashSet::new()), 0);
        assert_eq!(slots_taken(&[None], &HashSet::new()), 1);
        // The step of a run is the run.
        assert_eq!(slots_taken(&[Some(one)], &here), 1);
        // A run without a step, one whose step is about to say why it failed, and one to come.
        assert_eq!(slots_taken(&[Some(two), None], &here), 3);
    }
}
