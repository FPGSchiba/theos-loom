//! The end of a run is stored (spec P05 §11.7): tried again until it works or the server stops. Until
//! then the run is one this process works on, so its slot stays taken and nobody ends its record.

use std::time::Duration;

use loom_core::run::{RawStreamStore, RunId};
use loom_run::launcher::Launcher;
use loom_store::StoreError;
use loom_store::runs::RunEnd;

use super::{Driver, DriverError, RunWatch};

/// The wait after the first write that failed; it doubles up to [`LONGEST_WAIT`].
const FIRST_WAIT: Duration = Duration::from_millis(250);
/// The longest wait between two writes.
const LONGEST_WAIT: Duration = Duration::from_secs(30);

impl<L, S> Driver<L, S>
where
    L: Launcher + 'static,
    S: RawStreamStore + Clone + 'static,
{
    /// Stores how the recorded run ended, after `watch` was told and did its part: a crash between the
    /// two leaves a hold too many, never a run that is started again without the wait it asked for.
    pub(super) async fn store_end(
        &self,
        run: RunId,
        end: &RunEnd,
        watch: &dyn RunWatch,
    ) -> Result<(), DriverError> {
        self.until_it_works(run, || watch.ends(&end.stop_cause, end.worked))
            .await?;
        let stored = self.until_it_works(run, || self.runs.end(run, end)).await?;
        watch.ended();
        stored
            .map(drop)
            .ok_or_else(|| StoreError::NoSuchRun { run }.into())
    }

    /// Writes what belongs to the end of `run`, again and again until it works. Once the server stops,
    /// the next failure is the last one.
    async fn until_it_works<T, F>(
        &self,
        run: RunId,
        mut write: impl FnMut() -> F,
    ) -> Result<T, StoreError>
    where
        F: Future<Output = Result<T, StoreError>>,
    {
        let mut wait = FIRST_WAIT;
        loop {
            match write().await {
                Ok(done) => return Ok(done),
                Err(error) if self.stopping.is_cancelled() => return Err(error),
                Err(error) => {
                    tracing::warn!(%run, ?wait, "the run's end cannot be stored; trying again: {error}");
                }
            }
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.stopping.cancelled() => {}
            }
            wait = (wait * 2).min(LONGEST_WAIT);
        }
    }
}
