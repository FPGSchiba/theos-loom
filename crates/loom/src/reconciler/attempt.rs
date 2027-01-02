//! One step, and the holds it is the try of: what it came to becomes the end of a hold or a new one. The
//! rule is in `holding`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use loom_core::decider::BoxFuture;
use loom_core::fault::{Fault, Place};
use loom_core::reconcile::Step;
use loom_core::reconcile::holds::{Hold, StepKind};
use loom_core::run::{RunId, StopCause};
use loom_store::StoreError;
use loom_store::holds::NextTry;

use super::flight::Slot;
use super::holding::Holding;
use super::run_end::{Wait, held_by, is_past, worker_started};
use super::told::without_credentials;
use crate::driver::{Reached, RunWatch};
use crate::step::{StepDeps, StepError, execute_watched, fault};

/// One step, and the holds it is the try of.
pub(super) struct Attempt {
    holding: Holding,
    /// `None` for a step that needs only the database: nothing holds it.
    kind: Option<StepKind>,
    /// The step's item, as a place.
    item: Place,
    /// Where the step may fail.
    touches: Vec<Place>,
    /// The holds it tries that have not ended yet, as they were when the try began.
    carried: Mutex<Vec<Hold>>,
    /// How far its run has come.
    past: Mutex<Vec<Reached>>,
    slot: Slot,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Attempt {
    pub(super) fn new(
        holding: Holding,
        kind: Option<StepKind>,
        item: Place,
        touches: Vec<Place>,
        carried: Vec<Hold>,
        slot: Slot,
    ) -> Self {
        Self {
            holding,
            kind,
            item,
            touches,
            carried: Mutex::new(carried),
            past: Mutex::default(),
            slot,
        }
    }

    /// Executes `step` and writes what it came to. Returns whether another pass has something new to
    /// decide from.
    pub(super) async fn make(self: Arc<Self>, deps: &StepDeps, step: &Step) -> bool {
        let watch: Arc<dyn RunWatch> = Arc::clone(&self) as _;
        match execute_watched(deps, step, &watch).await {
            Ok(()) => {
                if self.kind == Some(StepKind::Start) {
                    self.end_what_is_past().await;
                } else {
                    self.end(|_| true).await;
                }
                // Polling a PR changes nothing a pass could act on again at once.
                !matches!(step, Step::PollPr { .. })
            }
            Err(error) => self.failed(&error, deps, step).await,
        }
    }

    /// The step failed: its fault becomes a hold.
    async fn failed(&self, error: &StepError, deps: &StepDeps, step: &Step) -> bool {
        let found = match self.kind {
            Some(kind) if !self.holding.is_stopping() => fault::of(error, step, deps)
                .await
                .map(|found| (kind, found)),
            Some(_) | None => None,
        };
        // Asked again: what is asked about a repository may fail because of a shutdown, too.
        let error = without_credentials(&error.to_string());
        let Some((kind, found)) = found.filter(|_| !self.holding.is_stopping()) else {
            tracing::warn!(%error, ?step, "a step failed; the next poll asks again");
            return false;
        };
        let found = self.within_reach(found);
        tracing::warn!(%error, ?step, place = %found.place, "a step failed; its place is held");
        if let Err(unwritten) = self.write(&found, kind, NextTry::Gap).await {
            tracing::warn!(place = %found.place, "the hold cannot be written: {unwritten}");
            return false;
        }
        // Whoever does not need the place goes on at once. Without a gap the step itself would, too.
        self.holding.has_gaps()
    }

    /// The fault at a place whose hold stops this step. A repository that only an earlier run of the
    /// item worked in is the item's own matter: no hold on it would be looked at.
    fn within_reach(&self, fault: Fault) -> Fault {
        if self.touches.contains(&fault.place) {
            return fault;
        }
        Fault::new(self.item.clone(), fault.to_string())
    }

    /// Writes the hold of `fault`. At the step's own item or component it ends the others it carried: no
    /// other step may be there to do it.
    async fn write(&self, fault: &Fault, kind: StepKind, next: NextTry) -> Result<(), StoreError> {
        let its_try = lock(&self.carried).iter().any(|c| c.place == fault.place);
        self.holding.write(fault, kind, next, its_try).await?;
        // It failed there, so nothing that follows ends it.
        lock(&self.carried).retain(|c| c.place != fault.place);
        if matches!(fault.place, Place::Item { .. } | Place::Component { .. }) {
            self.end(|place| *place != Place::Claude).await;
        }
        Ok(())
    }

    /// Ends the carried holds at the places the worker got past.
    async fn end_what_is_past(&self) {
        let past = lock(&self.past).clone();
        self.end(|place| past.iter().any(|reached| is_past(*reached, place)))
            .await;
    }

    /// Ends the carried holds on `which` places. One that cannot be ended is carried on: the next call
    /// tries it again.
    async fn end(&self, which: impl Fn(&Place) -> bool) {
        let past: Vec<Hold> = {
            let carried = lock(&self.carried);
            let past = carried.iter().filter(|c| which(&c.place));
            past.cloned().collect()
        };
        for tried in past {
            match self.holding.ends(&tried).await {
                Ok(ended) => {
                    lock(&self.carried).retain(|carried| carried.id != tried.id);
                    if ended {
                        self.holding.wake();
                    }
                }
                Err(error) => {
                    tracing::warn!(place = %tried.place, kind = %tried.kind, "the hold cannot be ended now: {error}");
                }
            }
        }
    }
}

impl RunWatch for Attempt {
    fn begins(&self, run: RunId) {
        self.slot.run_begins(run);
    }

    fn reached(&self, what: Reached) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            lock(&self.past).push(what);
            self.end_what_is_past().await;
        })
    }

    fn ends<'a>(&'a self, cause: &'a StopCause) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(async move {
            // Whether the model spoke is not told by a cause: only its own message ends the account's hold.
            lock(&self.past).extend(worker_started(cause).then_some(Reached::Worker));
            self.end_what_is_past().await;
            let Some((fault, next)) = held_by(cause) else {
                return Ok(());
            };
            // A container that the shutdown took away is no fault. What a run learned of the account, or of
            // its model's price, is as true after the restart.
            if matches!(cause, StopCause::Loom { .. }) && self.holding.is_stopping() {
                return Ok(());
            }
            let next = match next {
                Wait::Restart => NextTry::Restart,
                Wait::Reset(at) if at > self.holding.store().now().await? => NextTry::At(at),
                // A reset that has passed says nothing of when the limit ends.
                Wait::Gap | Wait::Reset(_) => NextTry::Gap,
            };
            let fault = self.within_reach(fault);
            let what = without_credentials(&fault.what);
            tracing::warn!(place = %fault.place, "a run ended for Loom's reasons: {what}");
            self.write(&fault, StepKind::Start, next).await
        })
    }

    fn ended(&self) {
        self.slot.run_ended();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use loom_core::state::{ItemKind, ItemRef};
    use loom_store::PgPool;

    use super::*;
    use crate::reconciler::flight::Flights;
    use crate::reconciler::stopping::Stopping;

    // A hold that no step looks at would be over at once, and its step would be tried on every pass.
    // AC: TU-05.4
    #[tokio::test]
    async fn a_fault_where_no_hold_would_stop_the_step_is_its_item_s() {
        let pool = PgPool::connect_lazy("postgres://nowhere/none").expect("a URL");
        let item = ItemRef {
            project: "p".into(),
            kind: ItemKind::Story,
            key: "S1".into(),
            component: "c".into(),
            epic: None,
        };
        let flights = Arc::new(Flights::default());
        let flight = flights.enter(&item, false).expect("it is free");
        let repository = |repo: &str| Place::Repository { repo: repo.into() };
        let minute = Duration::from_mins(1);
        let attempt = Attempt::new(
            Holding::new(pool, minute, Stopping::default(), Arc::default()),
            Some(StepKind::Finish),
            fault::place_of(&item),
            vec![Place::Host, repository("o/new")],
            Vec::new(),
            flight.slot(),
        );

        let looked_at = Fault::new(repository("o/new"), "away");
        assert_eq!(attempt.within_reach(looked_at.clone()), looked_at);
        // The run worked in the repository that the component had then.
        let told = attempt.within_reach(Fault::new(repository("o/old"), "away"));
        assert_eq!(told.place, fault::place_of(&item));
        assert_eq!(told.what, "repository o/old: away");
    }
}
