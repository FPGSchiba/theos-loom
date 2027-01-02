//! The one place where the faults of steps become holds, and holds end (spec P05 §11.3).
//!
//! The order of the writes around a step is what a crash or a database that goes away leaves behind:
//! 1. [`Holding::settle`], before any step of a pass starts: the holds that are over end, and the next
//!    try of every hold that a step carries moves on. If the step never runs, or what it came to cannot
//!    be written, the hold waits for its gap all the same. If this fails, no step starts;
//! 2. the step. A start tells how far it has come, and its holds end one by one as soon as the worker
//!    got past their places. What a run's end asks to wait for is written before the end itself;
//! 3. a step of another kind that is done ends the holds it carried. One that fails writes the hold of
//!    its fault; the others it carried stay, with the next try that was written in 1.
//!
//! A step ends only holds it carried, and only while nobody made them wait longer meanwhile. One that
//! began before something broke does not prove that it works again. And nothing stays for ever: a hold that could not be ended is tried again when it is due, or
//! is over once no step wants to try it.

use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use loom_core::decider::BoxFuture;
use loom_core::fault::{Fault, Place, WHAT_CHARS};
use loom_core::reconcile::holds::{Hold, StepKind, gap, touches};
use loom_core::reconcile::{Decision, Facts, Step};
use loom_core::run::{RunId, StopCause};
use loom_store::holds::{HoldStore, NextTry};
use loom_store::{PgPool, StoreError};
use regex::Regex;

use super::flight::Slot;
use super::stopping::Stopping;
use crate::driver::{Reached, RunWatch};
use crate::step::{StepDeps, StepError, execute_watched, fault};

/// What a URL may hold before its host: a name and a password or a token.
static CREDENTIALS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"://[^/\s@]*@").ok());
/// The same at the end of a text that was cut there.
static CUT_CREDENTIALS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"://[^/\s@]*$").ok());

/// Loom's holds, as the reconciler keeps them.
#[derive(Debug, Clone)]
pub(super) struct Holding {
    store: HoldStore,
    /// The poll interval in seconds, which the gaps start at.
    poll: u64,
    stopping: Stopping,
}

impl Holding {
    pub(super) fn new(pool: PgPool, poll_interval: Duration, stopping: Stopping) -> Self {
        Self {
            store: HoldStore::new(pool, poll_interval),
            poll: poll_interval.as_secs(),
            stopping,
        }
    }

    pub(super) fn store(&self) -> &HoldStore {
        &self.store
    }

    /// Whether the server stops: what fails from then on may fail because of that, so it is no fault.
    pub(super) fn is_stopping(&self) -> bool {
        self.stopping.is_on()
    }

    /// Writes what a pass decided about the holds, before one of its steps starts.
    ///
    /// # Errors
    /// Database errors; no step may start then.
    pub(super) async fn settle(
        &self,
        decision: &Decision,
        facts: &Facts,
    ) -> Result<(), StoreError> {
        for (place, kind) in &decision.over {
            tracing::info!(%place, %kind, "nothing waits for the hold any more; it is over");
            self.store.end(place, *kind).await?;
        }
        for later in &decision.later {
            let fault = Fault::new(fault::place_of(&later.item), later.what.as_str());
            let until = NextTry::At(later.until);
            self.store
                .hold(&fault, StepKind::Start, until, facts.now)
                .await?;
        }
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
            let tried =
                |(place, kind): &(Place, StepKind)| *place == hold.place && *kind == hold.kind;
            if decision.tried.iter().any(tried) {
                self.tries(hold, facts.now).await?;
            }
        }
        Ok(())
    }

    /// The hold is tried now: its next try moves on, before anything else happens.
    pub(super) async fn tries(&self, hold: &Hold, now: i64) -> Result<Carried, StoreError> {
        let carried = self.carried(hold, now);
        self.store
            .tried(&hold.place, hold.kind, carried.next_try)
            .await?;
        Ok(carried)
    }

    fn carried(&self, hold: &Hold, now: i64) -> Carried {
        let wait = i64::try_from(gap(hold.tries, self.poll)).unwrap_or(i64::MAX);
        Carried {
            place: hold.place.clone(),
            next_try: now.saturating_add(wait),
        }
    }

    /// The try of the hold got past its place.
    pub(super) async fn works(&self, tried: &Carried, kind: StepKind) -> Result<(), StoreError> {
        let ended = self
            .store
            .end_tried(&tried.place, kind, tried.next_try)
            .await?;
        if ended {
            tracing::info!(place = %tried.place, %kind, "it works again");
        }
        Ok(())
    }

    /// Writes the hold of a fault. One that the step `carried` failed again; any other fault opens a
    /// hold, or makes the open one wait longer, as the step was no try of it. So does one that somebody
    /// else made wait longer since the try began: a known reset is not forgotten for a gap.
    pub(super) async fn write(
        &self,
        fault: &Fault,
        kind: StepKind,
        next: NextTry,
        carried: Option<&Carried>,
    ) -> Result<(), StoreError> {
        let fault = Fault::new(fault.place.clone(), without_credentials(&fault.what));
        let now = self.store.now().await?;
        let unchanged = |hold: &Hold| {
            hold.kind == kind
                && carried
                    .is_some_and(|c| hold.place == c.place && hold.next_try == Some(c.next_try))
        };
        if self.store.current().await?.iter().any(unchanged) {
            self.store.fail(&fault, kind, next, now).await.map(drop)
        } else {
            self.store.hold(&fault, kind, next, now).await
        }
    }

    /// What `step` of this pass carries; `slot` is what it takes while it starts a run.
    pub(super) fn attempt(
        &self,
        step: &Step,
        decision: &Decision,
        facts: &Facts,
        slot: Slot,
    ) -> Attempt {
        let item = fault::item_of(step);
        let touches = facts
            .items
            .iter()
            .find(|i| i.item.kind == item.kind && i.item.key == item.key)
            .map(|of| touches(step, of, &facts.places))
            .unwrap_or_default();
        // One step a pass tries a hold, so a tried hold of this kind at one of its places is its own.
        let carried = decision
            .tried
            .iter()
            .filter(|(place, kind)| Some(*kind) == step.kind() && touches.contains(place))
            .filter_map(|(place, kind)| {
                let mut holds = facts.holds.iter();
                holds.find(|hold| hold.place == *place && hold.kind == *kind)
            })
            .map(|hold| self.carried(hold, facts.now))
            .collect();
        Attempt {
            holding: self.clone(),
            kind: step.kind(),
            item: fault::place_of(item),
            touches,
            carried: Mutex::new(carried),
            past: Mutex::default(),
            slot,
        }
    }
}

/// A hold that a step tries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Carried {
    pub(super) place: Place,
    /// The next try, as it was written when this one began, in Unix seconds.
    next_try: i64,
}

/// One step, and the holds it is the try of.
pub(super) struct Attempt {
    holding: Holding,
    /// `None` for a step that needs only the database: nothing holds it.
    kind: Option<StepKind>,
    /// The step's item, as a place.
    item: Place,
    /// Where the step may fail.
    touches: Vec<Place>,
    /// The holds it tries that have not ended yet.
    carried: Mutex<Vec<Carried>>,
    /// How far its run has come.
    past: Mutex<Vec<Reached>>,
    slot: Slot,
}

fn lock<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Attempt {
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
        self.holding.poll > 0
    }

    /// The fault at a place whose hold stops this step. A repository that only an earlier run of the
    /// item worked in is the item's own matter: no hold on it would be looked at.
    fn within_reach(&self, fault: Fault) -> Fault {
        if self.touches.contains(&fault.place) {
            return fault;
        }
        Fault::new(self.item.clone(), fault.to_string())
    }

    async fn write(&self, fault: &Fault, kind: StepKind, next: NextTry) -> Result<(), StoreError> {
        let carried = lock(&self.carried)
            .iter()
            .find(|c| c.place == fault.place)
            .cloned();
        self.holding
            .write(fault, kind, next, carried.as_ref())
            .await?;
        // It failed there, so nothing that follows ends it.
        lock(&self.carried).retain(|c| c.place != fault.place);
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
        let Some(kind) = self.kind else { return };
        let past: Vec<Carried> = {
            let carried = lock(&self.carried);
            carried
                .iter()
                .filter(|c| which(&c.place))
                .cloned()
                .collect()
        };
        for tried in past {
            match self.holding.works(&tried, kind).await {
                Ok(()) => lock(&self.carried).retain(|carried| *carried != tried),
                Err(error) => {
                    tracing::warn!(place = %tried.place, %kind, "the hold cannot be ended now: {error}");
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

    fn ends<'a>(
        &'a self,
        cause: &'a StopCause,
        worked: bool,
    ) -> BoxFuture<'a, Result<(), StoreError>> {
        Box::pin(async move {
            {
                let mut past = lock(&self.past);
                past.extend(worker_started(cause).then_some(Reached::Worker));
                past.extend(worked.then_some(Reached::Model));
            }
            self.end_what_is_past().await;
            let Some((fault, next)) = held_by(cause) else {
                return Ok(());
            };
            // A container that the shutdown took away is no fault; the account's limits are.
            if matches!(next, Wait::Gap) && self.holding.is_stopping() {
                return Ok(());
            }
            let next = match next {
                Wait::Restart => NextTry::Restart,
                Wait::Reset(at) if at > self.holding.store.now().await? => NextTry::At(at),
                // A reset that has passed says nothing of when the limit ends.
                Wait::Gap | Wait::Reset(_) => NextTry::Gap,
            };
            let fault = self.within_reach(fault);
            tracing::warn!(place = %fault.place, "a run ended for Loom's reasons: {}", fault.what);
            self.write(&fault, StepKind::Start, next).await
        })
    }

    fn ended(&self) {
        self.slot.run_ended();
    }
}

/// Whether a start that has come this far got past `place`.
fn is_past(reached: Reached, place: &Place) -> bool {
    let needed = match place {
        Place::Decider => Reached::Decider,
        Place::Host
        | Place::Repository { .. }
        | Place::Component { .. }
        // Its brief was built, and its branch is as its next attempt needs it.
        | Place::Item { .. } => Reached::Worker,
        Place::Claude => Reached::Model,
    };
    needed == reached
}

/// Whether the CLI must have started for a run to end so.
fn worker_started(cause: &StopCause) -> bool {
    match cause {
        StopCause::Completed
        | StopCause::Failed { .. }
        | StopCause::Cap(_)
        | StopCause::NoPrice { .. }
        | StopCause::RateLimited { .. }
        | StopCause::AuthFailed => true,
        StopCause::Cancelled => false,
        StopCause::Loom { fault, .. } => fault.place == Place::Claude,
    }
}

/// How long the next start waits after a run's end.
enum Wait {
    Gap,
    /// Until the account's limit resets, as Unix seconds.
    Reset(i64),
    /// A restart reads the sign-in and the prices anew.
    Restart,
}

/// What the end of a run holds back every start for; `None` when it is the worker's own.
fn held_by(cause: &StopCause) -> Option<(Fault, Wait)> {
    match cause {
        StopCause::Completed
        | StopCause::Failed { .. }
        | StopCause::Cap(_)
        | StopCause::Cancelled => None,
        StopCause::RateLimited { resets_at } => Some((
            Fault::new(Place::Claude, "the plan's rate limit is reached"),
            resets_at.map_or(Wait::Gap, Wait::Reset),
        )),
        StopCause::AuthFailed => Some((
            Fault::new(Place::Claude, "the CLI's sign-in failed"),
            Wait::Restart,
        )),
        StopCause::NoPrice { model } => {
            let what =
                format!("there is no price for the model `{model}`, and the run has a spend cap");
            Some((Fault::new(Place::Host, what), Wait::Restart))
        }
        StopCause::Loom { fault, .. } => Some((fault.clone(), Wait::Gap)),
    }
}

/// `text` without what its URLs hold before their host. Loom's own tokens are never in an error; a
/// `component.toml` or the configuration may name a URL with one in it.
fn without_credentials(text: &str) -> String {
    let hide = |regex: &LazyLock<Option<Regex>>, text: &str, by: &str| match &**regex {
        Some(regex) => regex.replace_all(text, by).into_owned(),
        // The pattern is a constant that a test reads; without it nothing is told.
        None => String::new(),
    };
    let hidden = hide(&CREDENTIALS, text, "://***@");
    if text.chars().count() < WHAT_CHARS {
        return hidden;
    }
    hide(&CUT_CREDENTIALS, &hidden, "://***")
}

#[cfg(test)]
mod tests {
    use loom_core::run::CapKind;
    use loom_core::state::{ItemKind, ItemRef};

    use super::*;
    use crate::reconciler::flight::Flights;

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
        let attempt = Attempt {
            holding: Holding::new(pool, Duration::from_mins(1), Stopping::default()),
            kind: Some(StepKind::Finish),
            item: fault::place_of(&item),
            touches: vec![Place::Host, repository("o/new")],
            carried: Mutex::default(),
            past: Mutex::default(),
            slot: flight.slot(),
        };

        let looked_at = Fault::new(repository("o/new"), "away");
        assert_eq!(attempt.within_reach(looked_at.clone()), looked_at);
        // The run worked in the repository that the component had then.
        let told = attempt.within_reach(Fault::new(repository("o/old"), "away"));
        assert_eq!(told.place, fault::place_of(&item));
        assert_eq!(told.what, "repository o/old: away");
    }

    #[test]
    fn what_a_url_holds_before_its_host_is_never_told() {
        for (text, told) in [
            (
                "`git fetch https://x:tok@host/o/r` failed: https://tok@host: no",
                "`git fetch https://***@host/o/r` failed: https://***@host: no",
            ),
            (
                "git@github.com:o/r.git and https://host/o/r stay",
                "git@github.com:o/r.git and https://host/o/r stay",
            ),
            ("at https://host", "at https://host"),
        ] {
            assert_eq!(without_credentials(text), told);
        }
        // Cut in the middle of the token.
        let cut = Fault::new(
            Place::Host,
            format!("{}https://x:secret-token@host", "a".repeat(WHAT_CHARS - 16)),
        );
        assert!(cut.what.ends_with("https://x:secret"), "{}", cut.what);
        let told = without_credentials(&cut.what);
        assert!(told.ends_with("https://***"), "{told}");
    }

    // AC: TU-05.4
    #[test]
    fn a_start_is_past_a_place_once_the_worker_needed_it_no_more() {
        let repository = Place::Repository { repo: "o/n".into() };
        let component = Place::Component {
            component: "c".into(),
        };
        let item = Place::Item {
            kind: ItemKind::Story,
            key: "S1".into(),
        };
        for (place, needed) in [
            (Place::Decider, Reached::Decider),
            (Place::Host, Reached::Worker),
            (repository, Reached::Worker),
            (component, Reached::Worker),
            (item, Reached::Worker),
            (Place::Claude, Reached::Model),
        ] {
            for reached in [Reached::Decider, Reached::Worker, Reached::Model] {
                assert_eq!(is_past(reached, &place), reached == needed, "{place}");
            }
        }
    }

    // AC: TU-05.4
    #[test]
    fn only_an_end_for_loom_s_reasons_holds_anything() {
        for own in [
            StopCause::Completed,
            StopCause::Failed { exit_code: Some(1) },
            StopCause::Cap(CapKind::WallTime),
            StopCause::Cancelled,
        ] {
            assert!(held_by(&own).is_none(), "{own:?}");
            assert_eq!(worker_started(&own), own != StopCause::Cancelled);
        }
        let place = |cause| held_by(&cause).map(|(fault, _)| fault.place);
        let limit = StopCause::RateLimited { resets_at: None };
        assert_eq!(place(limit), Some(Place::Claude));
        assert_eq!(place(StopCause::AuthFailed), Some(Place::Claude));
        let no_price = StopCause::NoPrice { model: "m".into() };
        assert_eq!(place(no_price), Some(Place::Host));
        for (at, started) in [(Place::Claude, true), (Place::Host, false)] {
            let ended = StopCause::Loom {
                fault: Fault::new(at.clone(), "broken"),
                worked: false,
            };
            assert_eq!(worker_started(&ended), started);
            assert_eq!(place(ended), Some(at));
        }
    }
}
