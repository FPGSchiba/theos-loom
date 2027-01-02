//! The part of the run driver the steps use, as a trait: the steps hold one `Arc<dyn RunDriver>`
//! and stay free of the driver's launcher and stream-store types.

use loom_core::decider::BoxFuture;
use loom_core::run::{RawStreamStore, RunId};
use loom_run::launcher::Launcher;
use loom_store::runs::RunRow;

use crate::driver::{Captured, Driver, DriverError, RunPlan, RunResult, Settled, StartHook};
use crate::inspect::{InspectError, InspectRepo};

/// What the steps ask of the run driver.
pub trait RunDriver: Send + Sync {
    /// Runs `plan` to its worker's end, calling `started` when the run is about to start.
    fn run(
        &self,
        plan: RunPlan,
        started: Option<StartHook>,
    ) -> BoxFuture<'_, Result<RunResult, DriverError>>;

    /// Loom's inspection repository of the repository `slug` (`owner/name`).
    fn inspection<'a>(&'a self, slug: &'a str) -> BoxFuture<'a, Result<InspectRepo, InspectError>>;

    /// Captures the ended run `row` of `plan` and judges it, as far as that is missing.
    fn settle<'a>(
        &'a self,
        row: &'a RunRow,
        plan: &'a RunPlan,
    ) -> BoxFuture<'a, Result<Settled, DriverError>>;

    /// The capture of the run `row` of `plan` (its refs in the inspection repository and its
    /// folder); `None` when there is none, or when it is gone.
    fn captured<'a>(
        &'a self,
        row: &'a RunRow,
        plan: &'a RunPlan,
    ) -> BoxFuture<'a, Result<Option<Captured>, DriverError>>;

    /// Closes `run` of `plan` and removes its data, once its work is pushed or dropped.
    fn discard<'a>(
        &'a self,
        run: RunId,
        plan: &'a RunPlan,
    ) -> BoxFuture<'a, Result<(), DriverError>>;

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

    fn settle<'a>(
        &'a self,
        row: &'a RunRow,
        plan: &'a RunPlan,
    ) -> BoxFuture<'a, Result<Settled, DriverError>> {
        Box::pin(Driver::settle(self, row, plan))
    }

    fn captured<'a>(
        &'a self,
        row: &'a RunRow,
        plan: &'a RunPlan,
    ) -> BoxFuture<'a, Result<Option<Captured>, DriverError>> {
        Box::pin(Driver::captured(self, row, plan))
    }

    fn discard<'a>(
        &'a self,
        run: RunId,
        plan: &'a RunPlan,
    ) -> BoxFuture<'a, Result<(), DriverError>> {
        Box::pin(Driver::discard(self, run, plan))
    }

    fn stop(&self) {
        Driver::stop(self);
    }
}
