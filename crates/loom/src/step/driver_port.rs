//! The part of the run driver the steps use, as a trait: the steps hold one `Arc<dyn RunDriver>`
//! and stay free of the driver's launcher and stream-store types.

use std::collections::HashSet;
use std::sync::Arc;

use loom_core::decider::BoxFuture;
use loom_core::run::{RawStreamStore, RunId};
use loom_run::launcher::Launcher;
use loom_store::runs::RunRow;

use crate::driver::{
    Captured, Driver, DriverError, RunPlan, RunResult, RunWatch, Settled, StartHook,
};
use crate::inspect::{InspectError, InspectRepo};

/// What the steps ask of the run driver.
pub trait RunDriver: Send + Sync {
    /// Runs `plan` to its worker's end, calling `started` when the run is about to start and telling
    /// `watch` how it goes.
    fn run(
        &self,
        plan: RunPlan,
        started: Option<StartHook>,
        watch: Arc<dyn RunWatch>,
    ) -> BoxFuture<'_, Result<RunResult, DriverError>>;

    /// Loom's inspection repository of the repository `slug` (`owner/name`).
    fn inspection<'a>(&'a self, slug: &'a str) -> BoxFuture<'a, Result<InspectRepo, InspectError>>;

    /// Captures the ended run `row` and judges it, as far as that is missing.
    fn settle<'a>(&'a self, row: &'a RunRow) -> BoxFuture<'a, Result<Settled, DriverError>>;

    /// The capture of the run `row` (its refs in the inspection repository and its
    /// folder); `None` when there is none, or when it is gone.
    fn captured<'a>(
        &'a self,
        row: &'a RunRow,
    ) -> BoxFuture<'a, Result<Option<Captured>, DriverError>>;

    /// Closes the run `row` and removes its data, once its work is pushed or dropped and nothing of it
    /// goes on any more.
    fn discard<'a>(&'a self, row: &'a RunRow) -> BoxFuture<'a, Result<(), DriverError>>;

    /// The runs this process works on.
    fn running(&self) -> HashSet<RunId>;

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
        watch: Arc<dyn RunWatch>,
    ) -> BoxFuture<'_, Result<RunResult, DriverError>> {
        Box::pin(self.run_watched(plan, started, watch))
    }

    fn inspection<'a>(&'a self, slug: &'a str) -> BoxFuture<'a, Result<InspectRepo, InspectError>> {
        Box::pin(Driver::inspection(self, slug))
    }

    fn settle<'a>(&'a self, row: &'a RunRow) -> BoxFuture<'a, Result<Settled, DriverError>> {
        Box::pin(Driver::settle(self, row))
    }

    fn captured<'a>(
        &'a self,
        row: &'a RunRow,
    ) -> BoxFuture<'a, Result<Option<Captured>, DriverError>> {
        Box::pin(Driver::captured(self, row))
    }

    fn discard<'a>(&'a self, row: &'a RunRow) -> BoxFuture<'a, Result<(), DriverError>> {
        Box::pin(Driver::discard(self, row))
    }

    fn running(&self) -> HashSet<RunId> {
        Driver::running(self)
    }

    fn stop(&self) {
        Driver::stop(self);
    }
}
