//! Who follows a run while the driver works on it (spec P05 §11.3, §11.7). The reconciler does: the
//! holds of a start end as soon as the worker got past their places, not when the run is over, and the
//! hold that a run's end asks for is written before the end is.

use loom_core::decider::BoxFuture;
use loom_core::run::{RunId, StopCause};
use loom_store::StoreError;

/// How far a start has come.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reached {
    /// The decider answered that it is there. The start step tells this, before the driver is asked.
    Decider,
    /// The worker's CLI has started: the host, the repositories and the component's settings work.
    Worker,
    /// The model's first own message has come.
    Model,
}

/// What the driver tells of one run.
pub trait RunWatch: Send + Sync {
    /// The run has its id and is about to be recorded.
    fn begins(&self, run: RunId);

    /// The run got this far; told once for each.
    fn reached(&self, what: Reached) -> BoxFuture<'_, ()>;

    /// The run ended for `cause`, and its record does not say so yet; `worked` is whether the model had
    /// written anything. The end is stored only once this has worked, so that whatever the cause makes
    /// wait is written first. Told again after an error.
    fn ends<'a>(
        &'a self,
        cause: &'a StopCause,
        worked: bool,
    ) -> BoxFuture<'a, Result<(), StoreError>>;

    /// The run's end is stored.
    fn ended(&self);
}

/// Nobody follows the run.
#[derive(Debug, Clone, Copy, Default)]
pub struct Unwatched;

impl RunWatch for Unwatched {
    fn begins(&self, _run: RunId) {}

    fn reached(&self, _what: Reached) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }

    fn ends<'a>(
        &'a self,
        _cause: &'a StopCause,
        _worked: bool,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(async { Ok(()) })
    }

    fn ended(&self) {}
}
