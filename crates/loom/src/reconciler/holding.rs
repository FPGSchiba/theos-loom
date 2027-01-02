//! The one place where Loom's holds are written: what a pass decides about them, and what a step comes
//! to (spec P05 §11.3). `attempt` follows one step; `polling` is the poll, which is no step of an item.
//!
//! **The rule.** A hold is known by its row and by how many failures it has met ([`Hold::id`],
//! [`Hold::failures`]). Every write is decided in the database, on the row as it is then:
//! - *Who moves it:* the pass, when it lets one step try it ([`Holding::tries`]), and only while the hold
//!   is as the pass read it. When it is not, no step that would try it starts in this pass.
//! - *Who counts:* a step that was the try of a hold and fails at its place, however many tries have begun
//!   since ([`Holding::write`]). A failure of any other step is noted without a count.
//! - *Who makes it wait longer:* every failure, and an item's rest. The later next try wins, so a gap never
//!   shortens a known reset.
//! - *Who ends it:* a try that got past the place ([`Holding::ends`]), or a pass that finds no step of its
//!   kind that needs the place, unless a failure was written since the try began, or since the pass read
//!   the hold.
//! - *Who ends it when the try never gets there:* a step that fails ends every other hold it carried,
//!   wherever it failed. Else an item that is refused for good, or a repository that is gone for good, would
//!   keep a shared place held for ever. Should the place still be broken, the next step there opens the hold
//!   again, and has paid nothing. Only the account's hold stays: it needs the model's own word, which is
//!   paid for.
//!
//! The order of the writes is what a crash or a database that goes away leaves behind:
//! 1. [`Holding::settle`], before any step of a pass starts. If it fails, no step starts. If a step never
//!    runs, or what it came to cannot be written, the holds it tried wait for their gap all the same;
//! 2. the step. A start tells how far it has come, and its holds end one by one as soon as the worker got
//!    past their places. What a run's end asks to wait for is written before the end itself;
//! 3. the step is done, and the holds it carried end; or it failed, and its fault is written. A hold that
//!    could not be ended is tried again when it is due, or is over once no step wants to try it.

use std::sync::Arc;
use std::time::Duration;

use loom_core::fault::{Fault, Place};
use loom_core::reconcile::holds::{Hold, StepKind, gap, touches};
use loom_core::reconcile::{Decision, Facts, Step};
use loom_store::holds::{HoldStore, NextTry};
use loom_store::{PgPool, StoreError};
use tokio::sync::Notify;

use super::attempt::Attempt;
use super::flight::Slot;
use super::stopping::Stopping;
use super::told::without_credentials;
use crate::step::fault;

/// Loom's holds, as the reconciler keeps them.
#[derive(Debug, Clone)]
pub(super) struct Holding {
    store: HoldStore,
    /// The poll interval in seconds, which the gaps start at.
    poll: u64,
    stopping: Stopping,
    /// Asks the loop for a pass: a hold that ends while its step goes on lets others start.
    wake: Arc<Notify>,
}

/// The holds that the steps of a pass try.
#[derive(Debug, Default)]
pub(super) struct Tries {
    /// Their next try has moved on: a step may try them.
    begun: Vec<Hold>,
    /// Somebody changed them since the pass read them: nobody tries them now.
    changed: Vec<Hold>,
}

impl Holding {
    pub(super) fn new(
        pool: PgPool,
        poll_interval: Duration,
        stopping: Stopping,
        wake: Arc<Notify>,
    ) -> Self {
        Self {
            store: HoldStore::new(pool, poll_interval),
            poll: poll_interval.as_secs(),
            stopping,
            wake,
        }
    }

    pub(super) fn store(&self) -> &HoldStore {
        &self.store
    }

    /// Whether the server stops: what fails from then on may fail because of that, so it is no fault.
    pub(super) fn is_stopping(&self) -> bool {
        self.stopping.is_on()
    }

    /// Whether the holds wait at all before their next try. They do, but in tests.
    pub(super) fn has_gaps(&self) -> bool {
        self.poll > 0
    }

    /// Asks for a pass: something new may start.
    pub(super) fn wake(&self) {
        self.wake.notify_one();
    }

    /// Writes what a pass decided about the holds, before one of its steps starts, and returns the holds
    /// that its steps try.
    ///
    /// # Errors
    /// Database errors; no step may start then.
    pub(super) async fn settle(
        &self,
        decision: &Decision,
        facts: &Facts,
    ) -> Result<Tries, StoreError> {
        let among = |which: &[(Place, StepKind)], hold: &Hold| {
            let mut which = which.iter();
            which.any(|(place, kind)| *place == hold.place && *kind == hold.kind)
        };
        for hold in facts.holds.iter().filter(|h| among(&decision.over, h)) {
            if self.store.end(hold).await? {
                tracing::info!(place = %hold.place, kind = %hold.kind, "nothing waits for the hold any more; it is over");
            }
        }
        for later in &decision.later {
            let why = Fault::new(fault::place_of(&later.item), later.what.as_str());
            self.store
                .rest(&why, StepKind::Start, later.until, facts.now)
                .await?;
        }
        let mut tries = Tries::default();
        for hold in &facts.holds {
            let back: Vec<String> = decision
                .held
                .iter()
                .filter(|(place, kind, _)| *place == hold.place && *kind == hold.kind)
                .map(|(_, _, key)| key.clone())
                .collect();
            if back != hold.holds_back {
                self.store.holds_back(&hold.place, hold.kind, &back).await?;
            }
            if among(&decision.tried, hold) {
                let begun = self.tries(hold, facts.now).await?;
                let list = if begun {
                    &mut tries.begun
                } else {
                    &mut tries.changed
                };
                list.push(hold.clone());
            }
        }
        Ok(tries)
    }

    /// The hold is tried now: its next try moves on, before anything else happens. Returns whether it may
    /// be tried: it is still as it was read.
    pub(super) async fn tries(&self, hold: &Hold, now: i64) -> Result<bool, StoreError> {
        let wait = i64::try_from(gap(hold.tries, self.poll)).unwrap_or(i64::MAX);
        self.store.tried(hold, now.saturating_add(wait)).await
    }

    /// The try of the hold got past its place. Returns whether that ended it.
    pub(super) async fn ends(&self, tried: &Hold) -> Result<bool, StoreError> {
        let ended = self.store.end(tried).await?;
        if ended {
            tracing::info!(place = %tried.place, kind = %tried.kind, "it works again");
        }
        Ok(ended)
    }

    /// Writes the hold of a fault that a step of `kind` met: `its_try` when it was the try of the hold at
    /// that place.
    pub(super) async fn write(
        &self,
        fault: &Fault,
        kind: StepKind,
        next: NextTry,
        its_try: bool,
    ) -> Result<(), StoreError> {
        let fault = Fault::new(fault.place.clone(), without_credentials(&fault.what));
        let now = self.store.now().await?;
        if its_try {
            self.store.fail(&fault, kind, next, now).await.map(drop)
        } else {
            self.store.hold(&fault, kind, next, now).await.map(drop)
        }
    }

    /// What `step` of this pass carries of the holds it `tries`; `slot` is what it takes while it starts a
    /// run. `None` when it would try a hold that has changed since the pass read it: the next pass decides
    /// again.
    pub(super) fn attempt(
        &self,
        step: &Step,
        tries: &Tries,
        facts: &Facts,
        slot: Slot,
    ) -> Option<Attempt> {
        let item = fault::item_of(step);
        let touches = facts
            .items
            .iter()
            .find(|i| i.item.kind == item.kind && i.item.key == item.key)
            .map(|of| touches(step, of, &facts.places))
            .unwrap_or_default();
        // One step a pass tries a hold, so a tried hold of this kind at one of its places is its own.
        let own = |hold: &&Hold| Some(hold.kind) == step.kind() && touches.contains(&hold.place);
        if tries.changed.iter().any(|hold| own(&hold)) {
            return None;
        }
        let carried = tries.begun.iter().filter(own).cloned().collect();
        let place = fault::place_of(item);
        Some(Attempt::new(
            self.clone(),
            step.kind(),
            place,
            touches,
            carried,
            slot,
        ))
    }
}
