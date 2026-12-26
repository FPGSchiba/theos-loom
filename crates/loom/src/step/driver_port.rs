//! The part of the run driver the steps use, as a trait: the steps hold one `Arc<dyn RunDriver>`
//! and stay free of the driver's launcher and stream-store types.

use loom_core::decider::BoxFuture;
use loom_core::run::{RawStreamStore, RunId};
use loom_run::launcher::Launcher;

use crate::driver::{Captured, Driver, DriverError, RunPlan, RunResult, StartHook};
use crate::inspect::{InspectError, InspectRepo};

/// What the steps ask of the run driver.
pub trait RunDriver: Send + Sync {
    /// Runs `plan` to its end, calling `started` when the run is about to start.
    fn run(
        &self,
        plan: RunPlan,
        started: Option<StartHook>,
    ) -> BoxFuture<'_, Result<RunResult, DriverError>>;

    /// Loom's inspection repository of the repository `slug` (`owner/name`).
    fn inspection<'a>(&'a self, slug: &'a str) -> BoxFuture<'a, Result<InspectRepo, InspectError>>;

    /// The capture of `run` (its refs in the inspection repository and its folder), while the
    /// run's finish is not done; `None` after a restart.
    fn captured(&self, run: RunId) -> Option<Captured>;

    /// Removes the capture of `run`, once its work is pushed or dropped.
    fn discard(&self, run: RunId) -> BoxFuture<'_, ()>;

    /// Cancels every run, for the server's shutdown; no run started afterwards gets anywhere.
    fn stop(&self);
}

impl<L, S> RunDriver for Driver<L, S>
where
    L: Launcher + 'static,
    S: RawStreamStore + Clone + 'static,
{
    fn run(
        &self,
        plan: RunPlan,
        started: Option<StartHook>,
    ) -> BoxFuture<'_, Result<RunResult, DriverError>> {
        Box::pin(self.run_with(plan, started))
    }

    fn inspection<'a>(&'a self, slug: &'a str) -> BoxFuture<'a, Result<InspectRepo, InspectError>> {
        Box::pin(Driver::inspection(self, slug))
    }

    fn captured(&self, run: RunId) -> Option<Captured> {
        Driver::captured(self, run)
    }

    fn discard(&self, run: RunId) -> BoxFuture<'_, ()> {
        Box::pin(Driver::discard(self, run))
    }

    fn stop(&self) {
        Driver::stop(self);
    }
}
