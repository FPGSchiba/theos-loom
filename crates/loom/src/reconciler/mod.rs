//! The reconciler loop (spec P05 R-c): gathers the facts, asks `loom_core::reconcile::decide`
//! what to do and executes each step (`crate::step::execute`).
//!
//! A pass runs on the poll timer (it polls the planning repo first) and whenever a step ends (it
//! reuses the poller's latest poll, which is the step's own when the step polled). Steps run in tasks of their own, so a step that starts a run does not
//! hold the pass; when a step ends it wakes the loop. An item with a step in progress when
//! the pass begins gets no step from it (`flight`). Before its first pass the loop recovers from a restart (`recovery`).
//!
//! Unix only, like the steps and the driver it runs.

mod flight;
mod patience;
mod recovery;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use loom_core::reconcile::{Decision, Step, Waiting, decide};
use loom_core::run::RunId;
use loom_core::state::ItemRef;
use loom_store::PgPool;
use loom_store::holds::HoldStore;
use thiserror::Error;
use time::OffsetDateTime;
use tokio::sync::Notify;
use tokio::time::{MissedTickBehavior, interval_at};
use tokio_util::sync::CancellationToken;

use crate::component_repo::slug_of;
use crate::config::Config;
use crate::facts::{FactsError, GatherInput, gather};
use crate::poll::{Poll, PollError};
use crate::step::{StepDeps, StepError, discard, execute};
use flight::{Flights, InFlight};
use patience::Patience;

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
    /// How long the finish of a run may fail in the same way before its item is blocked with it.
    pub finish_patience: Duration,
}

/// How long the server lets a finish fail in the same way: longer than an outage of GitHub that a
/// person would wait out.
const FINISH_PATIENCE: Duration = Duration::from_hours(1);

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
            finish_patience: FINISH_PATIENCE,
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
    /// The database failed.
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    /// The facts of a pass could not be gathered.
    #[error(transparent)]
    Facts(#[from] FactsError),
    /// The planning repo could not be polled.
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
    /// When this server started, by the database's clock (`auth_failed_since` compares its times).
    server_started: OffsetDateTime,
    /// Loom's holds.
    holds: HoldStore,
    /// The workflow kit's repository as `owner/name`, when its URL names one.
    kit_repo: Option<String>,
    flights: Arc<Flights>,
    /// Held by the pass that runs; the epics that waited for another's slicing in the last one.
    passing: tokio::sync::Mutex<Vec<Waiting>>,
    /// The finishes that fail, and since when.
    patience: Arc<Patience>,
    /// Woken when a step ends.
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
    /// A reconciler over `deps`. Its start time is the database's `now()`.
    ///
    /// # Errors
    /// [`ReconcilerError::Database`] when the clock cannot be read.
    pub async fn new(
        deps: StepDeps,
        pool: &PgPool,
        config: ReconcilerConfig,
        sweep: Sweep,
    ) -> Result<Self, ReconcilerError> {
        let server_started: OffsetDateTime =
            sqlx::query_scalar("select now()").fetch_one(pool).await?;
        Ok(Self {
            holds: HoldStore::new(pool.clone(), config.poll_interval),
            kit_repo: slug_of(&deps.settings.kit.repository),
            deps,
            config,
            sweep,
            server_started,
            flights: Arc::default(),
            passing: tokio::sync::Mutex::default(),
            patience: Arc::new(Patience::new(config.finish_patience)),
            wake: Arc::default(),
        })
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
    /// data of the runs that are still to be settled or finished, and closes every other run.
    /// [`Reconciler::run`] does it before its first pass.
    ///
    /// # Errors
    /// [`ReconcilerError`] when the sweep or the records fail.
    pub async fn recover(&self) -> Result<(), ReconcilerError> {
        recovery::recover(&self.sweep, &self.deps.stores.runs).await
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

    /// One pass: the poll, the facts, the steps. Each step whose item has no step in progress
    /// starts in a task of its own; the pass does not wait for them. Returns the steps it started.
    ///
    /// # Errors
    /// [`ReconcilerError`] when the poll or the facts fail; nothing is started then.
    pub async fn pass(&self, source: PollSource) -> Result<Vec<Step>, ReconcilerError> {
        // One pass at a time, and what is in flight comes first: a step that ends while the facts
        // are read may have changed what was read before, so its item waits for the next pass,
        // which its end wakes. Whatever was not in flight here has ended, and its poll, records and
        // moves are read below.
        let mut waited = self.passing.lock().await;
        let in_flight = self.flights.now();
        let poll = self.poll(source).await?;
        // A server that has recovered has no open record that is not running here.
        let open = self.deps.stores.runs.open().await?;
        let running_here: HashSet<RunId> = open.iter().map(|r| r.id).collect();
        self.close_what_is_over(&in_flight).await?;
        let input = GatherInput {
            poll: &poll,
            project: &self.deps.project,
            planning_repo: &self.deps.planning_repo,
            kit_repo: self.kit_repo.as_deref(),
            holds: &self.holds,
            running_here: &running_here,
            in_flight: &in_flight.items,
            server_started: self.server_started,
            max_runs: self.config.max_runs,
            now: self.holds.now().await?,
            poll_interval: self.config.poll_interval,
        };
        let mut facts = gather(&self.deps.stores, &input).await?;
        // A run whose step is about to record it already takes a place.
        let recorded: HashSet<_> = open.iter().map(|r| (r.kind, r.key.clone())).collect();
        facts.running += in_flight.starting.difference(&recorded).count();
        // Until the steps' faults are written as holds, nobody reads what was decided of them.
        let Decision { steps, waiting, .. } = decide(&facts);
        for w in waiting.iter().filter(|w| !waited.contains(w)) {
            tracing::info!(epic = %w.epic.key, waits_for = %w.holder.epic, pr = ?w.holder.pr, "the epic is sliced once the other slicing is merged or closed");
        }
        *waited = waiting;
        let mut started = Vec::new();
        for step in steps {
            let item = item_of(&step);
            let Some(flight) = self.flights.enter(item, starts_run(&step)) else {
                tracing::debug!(item = %item.key, "a step of the item is in progress; skipped");
                continue;
            };
            let (deps, wake, task) = (self.deps.clone(), Arc::clone(&self.wake), step.clone());
            let patience = Arc::clone(&self.patience);
            tokio::spawn(async move {
                let result = finish_or_block(&deps, &patience, &task).await;
                drop(flight);
                match result {
                    // Polling a PR changes nothing a pass could act on again at once.
                    Ok(()) if !matches!(task, Step::PollPr { .. }) => wake.notify_one(),
                    Ok(()) => {}
                    Err(error) => {
                        tracing::warn!(%error, step = ?task, "a step failed; the next poll asks again");
                    }
                }
            });
            started.push(step);
        }
        Ok(started)
    }

    /// Closes the ended runs that nobody needs and nobody closed, and removes their data: their item
    /// moved on without finishing them (an epic edited after its slicing blocked), or their container did
    /// not stop at once. The run of an item with a step in progress is that step's to close.
    async fn close_what_is_over(&self, in_flight: &InFlight) -> Result<(), ReconcilerError> {
        for run in recovery::over(&self.deps.stores.runs).await? {
            if in_flight.items.contains(&(run.kind, run.key.clone())) {
                continue;
            }
            tracing::info!(run = %run.id, item = %run.key, "nothing is left to do for the run; it is closed");
            if let Err(error) = self.deps.driver.discard(&run).await {
                tracing::warn!(%error, run = %run.id, "the run is not closed; the next pass tries again");
            }
        }
        Ok(())
    }

    /// The poll a pass decides from.
    async fn poll(&self, source: PollSource) -> Result<Arc<Poll>, ReconcilerError> {
        if source == PollSource::Last
            && let Some(poll) = self.deps.poller.latest()
        {
            return Ok(poll);
        }
        Ok(self.deps.poller.poll().await?)
    }
}

/// Executes `step`. A finish that keeps failing in the same way blocks its item with the cause and
/// drops the run's capture (`patience`): no item stays in its working state for ever over it.
async fn finish_or_block(
    deps: &StepDeps,
    patience: &Patience,
    step: &Step,
) -> Result<(), StepError> {
    let result = execute(deps, step).await;
    let Step::Finish { item, run } = step else {
        return result;
    };
    let error = match result {
        Err(error) if patience.is_over(*run, &error.to_string(), Instant::now()) => error,
        Err(error) => return Err(error),
        Ok(()) => {
            patience.forget(*run);
            return Ok(());
        }
    };
    let block = Step::Block {
        item: item.clone(),
        runs: vec![*run],
        note: format!("Loom could not finish run {run}: {error}"),
    };
    execute(deps, &block).await?;
    patience.forget(*run);
    discard(deps, *run).await
}

/// The item a step is about.
fn item_of(step: &Step) -> &ItemRef {
    match step {
        Step::IntakeEpic { epic }
        | Step::ReviewSlicing { epic, .. }
        | Step::MergeSlicing { epic, .. } => epic,
        Step::IntakeStory { story } => story,
        Step::StartRun { item, .. }
        | Step::Settle { item, .. }
        | Step::Finish { item, .. }
        | Step::Retry { item, .. }
        | Step::Block { item, .. }
        | Step::PollPr { item, .. }
        | Step::Move { item, .. } => item,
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
    use loom_core::state::{Cause, ItemKind, StoryState, Target};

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
            assert_eq!(item_of(step).key, "a", "{step:?}");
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
