//! The reconciler loop (spec P05 R-c): gathers the facts, asks `loom_core::reconcile::decide`
//! what to do and executes each step (`crate::step::execute`).
//!
//! A pass runs on the poll timer (it polls the planning repo first, `polling`) and whenever a step ends
//! (it reuses the poller's latest poll, which is the step's own when the step polled). Steps run in tasks
//! of their own, so a step that starts a run does not hold the pass; when a step ends it wakes the loop.
//! An item with a step in progress when the pass begins gets no step from it (`flight`). What runs, and
//! what has run, is known from the driver's set of runs and the records (`running`). Before its first pass
//! the loop recovers from a restart (`recovery`).
//!
//! A step that fails for Loom's reasons makes its place a hold, and blocks nothing (`holding`, `attempt`).
//!
//! Unix only, like the steps and the driver it runs.

mod attempt;
mod flight;
mod holding;
mod polling;
mod recovery;
mod run_end;
mod running;
mod stopping;
mod told;

use std::sync::Arc;
use std::time::Duration;

use loom_core::reconcile::{Decision, Facts, Step, Waiting, decide};
use loom_store::PgPool;
use thiserror::Error;
use tokio::sync::Notify;
use tokio::time::{MissedTickBehavior, interval_at};
use tokio_util::sync::CancellationToken;

use crate::component_repo::slug_of;
use crate::config::Config;
use crate::facts::{FactsError, GatherInput, gather};
use crate::poll::PollError;
use crate::step::{StepDeps, fault};
use flight::Flights;
use holding::{Holding, Tries};
use running::Closing;
use stopping::Stopping;
use told::without_credentials;

pub use recovery::{Sweep, no_sweep, workspace_sweep};

/// What the loop is configured with.
#[derive(Debug, Clone, Copy)]
pub struct ReconcilerConfig {
    /// How often the planning repo is polled and a pass runs.
    pub poll_interval: Duration,
    /// How many runs may run at once (R-d).
    pub max_runs: usize,
    /// How long a shutdown waits for steps in progress; after it the runs still going are cancelled
    /// (they use no retry), and what does not end then is left to the next start's recovery.
    pub shutdown_grace: Duration,
}

/// How long a shutdown waits for cancelled runs: their containers are stopped within ten seconds.
const STOP_LIMIT: Duration = Duration::from_secs(30);

impl ReconcilerConfig {
    /// What the server's configuration says of the loop.
    #[must_use]
    pub fn of(config: &Config) -> Self {
        Self {
            poll_interval: config.poll_interval,
            max_runs: config.max_runs,
            shutdown_grace: config.shutdown_grace,
        }
    }
}

/// Why the loop could not go on.
#[derive(Debug, Error)]
pub enum ReconcilerError {
    /// The sweep before the first pass failed.
    #[error("the sweep of leftovers failed: {0}")]
    Sweep(String),
    /// A store failed.
    #[error(transparent)]
    Store(#[from] loom_store::StoreError),
    /// The facts of a pass could not be gathered.
    #[error(transparent)]
    Facts(#[from] FactsError),
    /// The planning repo could not be polled, and there is no earlier poll to go on from.
    #[error(transparent)]
    Poll(#[from] PollError),
}

/// Which poll a pass decides from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollSource {
    /// Poll the planning repo now (the timer).
    Fresh,
    /// The latest poll, a step's own included, when there is one (a step ended).
    Last,
}

/// The reconciler of one project.
pub struct Reconciler {
    deps: StepDeps,
    config: ReconcilerConfig,
    sweep: Sweep,
    /// Loom's holds.
    holding: Holding,
    /// The workflow kit's repository as `owner/name`, when its URL names one.
    kit_repo: Option<String>,
    flights: Arc<Flights>,
    /// Held by the pass that runs; the epics that waited for another's slicing in the last one.
    passing: tokio::sync::Mutex<Vec<Waiting>>,
    /// Closes the runs that are over.
    closing: Closing,
    /// Whether the server stops.
    stopping: Stopping,
    /// Woken when a step ends, or when a hold ends while its step goes on.
    wake: Arc<Notify>,
}

impl std::fmt::Debug for Reconciler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Reconciler")
            .field("project", &self.deps.project)
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl Reconciler {
    /// A reconciler over `deps`, whose holds are in `pool`.
    #[must_use]
    pub fn new(deps: StepDeps, pool: &PgPool, config: ReconcilerConfig, sweep: Sweep) -> Self {
        let (stopping, wake) = (Stopping::default(), Arc::<Notify>::default());
        Self {
            holding: Holding::new(
                pool.clone(),
                config.poll_interval,
                stopping.clone(),
                Arc::clone(&wake),
            ),
            kit_repo: slug_of(&deps.settings.kit.repository),
            deps,
            config,
            sweep,
            flights: Arc::default(),
            passing: tokio::sync::Mutex::default(),
            closing: Closing::default(),
            stopping,
            wake,
        }
    }

    /// Asks the loop for a pass on the last poll, as a step's end does.
    pub fn trigger(&self) {
        self.wake.notify_one();
    }

    /// Waits until no step is in progress.
    pub async fn idle(&self) {
        self.flights.idle().await;
    }

    /// Recovers from a restart: ends the runs it left open as interrupted, sweeps leftovers but the
    /// data of the runs that are still to be settled or finished, closes every other run, and makes the
    /// holds due that a restart makes due.
    /// [`Reconciler::run`] does it before its first pass.
    ///
    /// # Errors
    /// [`ReconcilerError`] when the sweep or the records fail.
    pub async fn recover(&self) -> Result<(), ReconcilerError> {
        let runs = &self.deps.stores.runs;
        recovery::recover(&self.sweep, runs, self.holding.store()).await
    }

    /// Runs the loop until `cancel`: recovery, then a pass on every poll tick and every wake.
    /// On cancel no step is started; steps in progress get `shutdown_grace` to end. Then the runs
    /// still going are cancelled, so that no worker goes on without anyone watching its caps.
    ///
    /// Do not call it again in the same process after a shutdown that timed out: the steps it
    /// left would still be running, and its recovery would end their run records as interrupted.
    ///
    /// # Errors
    /// [`ReconcilerError`] when the recovery fails. A failing pass is logged and tried again on
    /// the next tick.
    pub async fn run(&self, cancel: CancellationToken) -> Result<(), ReconcilerError> {
        self.stopping.follow(&cancel);
        self.recover().await?;
        let mut timer = interval_at(
            tokio::time::Instant::now() + self.config.poll_interval,
            self.config.poll_interval,
        );
        timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut source = PollSource::Fresh;
        loop {
            if cancel.is_cancelled() {
                break;
            }
            if let Err(error) = self.pass(source).await {
                let error = without_credentials(&error.to_string());
                tracing::warn!(%error, "a pass of the reconciler failed");
            }
            source = tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                _ = timer.tick() => PollSource::Fresh,
                () = self.wake.notified() => PollSource::Last,
            };
        }
        if tokio::time::timeout(self.config.shutdown_grace, self.flights.idle())
            .await
            .is_err()
        {
            tracing::warn!("steps are still in progress at shutdown; their runs are cancelled");
            self.deps.driver.stop();
            if tokio::time::timeout(STOP_LIMIT, self.flights.idle())
                .await
                .is_err()
            {
                tracing::warn!("steps did not end when cancelled; the next start recovers them");
            }
        }
        Ok(())
    }

    /// One pass: the poll, the facts, the holds, the steps. Each step whose item has no step in progress
    /// starts in a task of its own; the pass does not wait for them. Returns the steps it started.
    ///
    /// A planning repo that cannot be polled is held, and the pass goes on from the last poll when there
    /// is one (spec P05 §11.2).
    ///
    /// # Errors
    /// [`ReconcilerError`] when the first poll, the facts or the holds fail; nothing is started then.
    pub async fn pass(&self, source: PollSource) -> Result<Vec<Step>, ReconcilerError> {
        // One pass at a time, and what is in flight comes first: a step that ends while the facts
        // are read may have changed what was read before, so its item waits for the next pass,
        // which its end wakes. Whatever was not in flight here has ended, and its poll, records and
        // moves are read below.
        let mut waited = self.passing.lock().await;
        let in_flight = self.flights.items();
        running::cut_off(&self.deps).await?;
        self.closing
            .close(&self.deps, &in_flight, source, &self.stopping)
            .await?;
        let Some(poll) = polling::poll(&self.holding, &self.deps, source).await? else {
            return Ok(Vec::new());
        };
        // In this order, and before the holds are read: a slot that is free then belonged to a run whose
        // hold, when its end asked for one, is written.
        let starting = self.flights.starting();
        let here = self.deps.driver.running();
        let running = running::slots_taken(&starting, &here);
        let input = GatherInput {
            poll: &poll,
            project: &self.deps.project,
            planning_repo: &self.deps.planning_repo,
            kit_repo: self.kit_repo.as_deref(),
            holds: self.holding.store(),
            running_here: &here,
            running,
            in_flight: &in_flight,
            max_runs: self.config.max_runs,
            now: self.holding.store().now().await?,
        };
        let facts = gather(&self.deps.stores, &input).await?;
        let decision = decide(&facts);
        for w in decision.waiting.iter().filter(|w| !waited.contains(w)) {
            tracing::info!(epic = %w.epic.key, waits_for = %w.holder.epic, pr = ?w.holder.pr, "the epic is sliced once the other slicing is merged or closed");
        }
        waited.clone_from(&decision.waiting);
        if self.stopping.is_on() {
            return Ok(Vec::new());
        }
        let tries = self.holding.settle(&decision, &facts).await?;
        Ok(self.start(&decision, &tries, &facts))
    }

    /// Starts the steps of a pass, each in a task of its own.
    fn start(&self, decision: &Decision, tries: &Tries, facts: &Facts) -> Vec<Step> {
        let mut started = Vec::new();
        for step in &decision.steps {
            let item = fault::item_of(step);
            let Some(flight) = self.flights.enter(item, starts_run(step)) else {
                tracing::debug!(item = %item.key, "a step of the item is in progress; skipped");
                continue;
            };
            let Some(attempt) = self.holding.attempt(step, tries, facts, flight.slot()) else {
                tracing::debug!(item = %item.key, "a hold that the step would try has changed; skipped");
                continue;
            };
            let (deps, wake, task) = (self.deps.clone(), Arc::clone(&self.wake), step.clone());
            tokio::spawn(async move {
                let news = Arc::new(attempt).make(&deps, &task).await;
                drop(flight);
                if news {
                    wake.notify_one();
                }
            });
            started.push(step.clone());
        }
        started
    }
}

/// Whether the step goes on to open a run record.
fn starts_run(step: &Step) -> bool {
    matches!(step, Step::StartRun { .. } | Step::Retry { .. })
}

#[cfg(test)]
mod tests {
    use loom_core::kit::Role;
    use loom_core::run::RunId;
    use loom_core::state::{Cause, ItemKind, ItemRef, StoryState, Target};

    use super::*;

    fn item(key: &str) -> ItemRef {
        ItemRef {
            project: "p".into(),
            kind: ItemKind::Story,
            key: key.into(),
            component: "c".into(),
            epic: None,
        }
    }

    #[test]
    fn every_step_names_its_item_and_only_run_steps_start_runs() {
        let steps = [
            Step::IntakeEpic { epic: item("a") },
            Step::IntakeStory { story: item("a") },
            Step::StartRun {
                item: item("a"),
                role: Role::Refiner,
                attempt: 1,
            },
            Step::Settle {
                item: item("a"),
                run: RunId::new(),
            },
            Step::Finish {
                item: item("a"),
                run: RunId::new(),
            },
            Step::Retry {
                item: item("a"),
                role: Role::Refiner,
                failed: RunId::new(),
            },
            Step::Block {
                item: item("a"),
                runs: Vec::new(),
                note: String::new(),
            },
            Step::ReviewSlicing {
                epic: item("a"),
                pr: 1,
            },
            Step::MergeSlicing {
                epic: item("a"),
                pr: 1,
            },
            Step::PollPr {
                item: item("a"),
                pr: 1,
            },
            Step::Move {
                item: item("a"),
                to: Target::Story(StoryState::Queued),
                cause: Cause::Scripted { note: "t".into() },
            },
        ];
        for step in &steps {
            assert_eq!(fault::item_of(step).key, "a", "{step:?}");
        }
        let starting: Vec<bool> = steps.iter().map(starts_run).collect();
        assert_eq!(
            starting,
            [
                false, false, true, false, false, true, false, false, false, false, false
            ]
        );
    }
}
