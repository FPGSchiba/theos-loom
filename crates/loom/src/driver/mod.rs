//! The run driver (spec §5.4, §11.4): runs one worker run, and settles it once it has ended.
//!
//! [`Driver::run`] starts the run through P03's runner and returns when the worker's end is stored. The
//! run's files (planning copy, brief, socket, `commit-msg` hook) are made right after the runner made
//! the run's id and clone, by the launcher wrapper in `prepare`; the run's record is written there
//! too. Events go into `run_events` while the run goes on (`events`). When it ends the driver stores
//! its end and stop cause (`ending`) and removes the socket and the planning copy. Until then the run is
//! in the set of runs this process works on (`running`), and whoever follows it (`follow`) is told how far
//! it has come. A run that needs nothing more
//! (its worker failed it, or Loom ended a refiner or slicer) is closed there, and its clone goes.
//!
//! [`Driver::settle`] (`settle`) does what is missing between the end and the verdict: it captures the
//! clone (`capture`), which is data from the worker's start on (decision 0058), and judges the capture
//! in Loom's inspection repository with the run's decider calls (`judge`). Nothing on the host reads
//! the clone after its capture, so the run directory is removed then, unless the configuration keeps
//! run directories for debugging (`keep_run_dirs`).
//!
//! The capture of a run whose finish is to come stays: the finish opens it ([`Driver::captured`]) and
//! pushes from Loom's repository. [`Driver::discard`] closes the run and removes what is left of it. A
//! run's data is found by its record alone, never through the memory of this process or today's
//! configuration.
//!
//! Unix only: the decider's socket is a Unix socket.

mod capture;
mod ending;
mod events;
pub(crate) mod faults;
mod follow;
mod judge;
mod plan_copy;
mod prepare;
mod running;
mod settle;
mod spec;

use std::collections::HashSet;
use std::path::Path;
use std::str::FromStr;
use std::sync::{Arc, Mutex, PoisonError};

use loom_core::decider::{BoxFuture, Decider};
use loom_core::fault::{Fault, Place};
use loom_core::kit::Role;
use loom_core::reconcile::RunOutcome;
use loom_core::run::{RawStreamStore, RunId, StopCause};
use loom_core::state::ItemRef;
use loom_run::caps::Caps;
use loom_run::config::{KitRef, RunConfig};
use loom_run::launcher::Launcher;
use loom_run::prices::PriceBook;
use loom_run::runner::{Ended, RunError, Runner};
use loom_run::workspace::run_dir;
use loom_store::StoreError;
use loom_store::runs::{RunEnd, RunRow, RunStore};
use thiserror::Error;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use loom_gate::repo::RepoId;

use crate::facts::outcome_of_ended;
use crate::git_auth::GitAuth;
use crate::inspect::{InspectError, InspectRepo};
use crate::poll::PlanningClone;
use crate::step::Remote;
use crate::verdict::BranchPrs;
use events::Recorded;
use prepare::{PrepLauncher, PrepareError, Shared, State};
use running::Running;

pub use capture::{Captured, Capturing, RunCapturer};
pub use follow::{Reached, RunWatch, Unwatched};
pub use settle::Settled;
pub use spec::{ENV_LOG, ENV_SOCKET, Placement, Settings};

/// What a caller does at the moment a run has its id and its files and is about to be recorded
/// and started: the step moves its item into the role's working state with the run's id as the
/// cause. When the store fails or refuses it, the run does not start and [`Driver::run_with`] fails with
/// [`DriverError::Record`].
pub type StartHook = Box<dyn FnOnce(RunId) -> BoxFuture<'static, Result<(), StoreError>> + Send>;

/// One run to make.
#[derive(Debug, Clone)]
pub struct RunPlan {
    /// The story (refiner, implementer) or the epic (slicer) the run works on.
    pub item: ItemRef,
    /// The worker's role.
    pub role: Role,
    /// The attempt of this role on the item, from 1.
    pub attempt: u8,
    /// The earlier runs of the story since its last restart from `queued`; the run's own id is
    /// added to them in its brief. Empty for a slicer.
    pub earlier_runs: Vec<RunId>,
    /// Loom's own clone of the planning repo, which the planning copy and the brief are made from.
    pub planning: PlanningClone,
    /// The repository the run's clone is made from: the component's, or the planning repo's for
    /// a slicer.
    pub repo_url: String,
    /// The same repository as `owner/name`, which `gh` is told (never the clone's remote).
    pub repo_slug: String,
    /// The branch the run works on.
    pub branch: String,
    /// The repository's default branch.
    pub default_branch: String,
    /// The pinned workflow kit.
    pub kit: KitRef,
    /// The kit's repository as `owner/name`, where a fault of its fetch is told.
    pub kit_slug: String,
    /// The run's caps.
    pub caps: Caps,
    /// The model, or the CLI's default.
    pub model: Option<String>,
}

/// How a run ended. Its end is stored; what Loom makes of it is for [`Driver::settle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunResult {
    /// The run.
    pub run: RunId,
    /// Why it ended.
    pub cause: StopCause,
}

/// A run could not be made or finished.
#[derive(Debug, Error)]
pub enum DriverError {
    /// The runner could not start the run.
    #[error(transparent)]
    Start(#[from] RunError),
    /// The run's files, record or socket could not be prepared; the run did not start.
    #[error("the run could not be prepared: {0}")]
    Prepare(Fault),
    /// The run ended and could not be captured or judged, by a fault of Loom's. Nothing of it is
    /// lost: it is settled again later.
    #[error("the run could not be settled: {0}")]
    Settle(Fault),
    /// The run's record could not be read, or written after the run ended.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The store failed while the run was prepared, or refused its start: what that is the fault of depends
    /// on its error, as the database has no place (spec P05 §11.2).
    #[error("{what}: {source}")]
    Record {
        /// What was being done.
        what: &'static str,
        /// The store's error.
        source: Arc<StoreError>,
    },
    /// The driver was stopped before the run was prepared.
    #[error("the run was cancelled before it was prepared")]
    Cancelled,
}

/// How the host signs in to the repositories the runs' clones are made from (umbrella §3.2: the
/// planning repo with the planning token, every other with the workers' token).
#[derive(Debug, Clone)]
pub struct RepoAuth {
    /// The planning repo, which a slicer's clone is made from. Its token never reaches a worker.
    pub planning: GitAuth,
    /// The component repositories, and the kit's.
    pub components: GitAuth,
}

impl RepoAuth {
    /// The machine's own credentials for every repository.
    #[must_use]
    pub fn ambient() -> Self {
        Self {
            planning: GitAuth::ambient(),
            components: GitAuth::ambient(),
        }
    }

    /// How to sign in to the repository a run of `role` works in.
    #[must_use]
    pub fn of(&self, role: Role) -> &GitAuth {
        match role {
            Role::Slicer => &self.planning,
            Role::Refiner | Role::Implementer => &self.components,
        }
    }
}

/// Runs worker runs.
///
/// [`Driver::run`] must be awaited to its end: a dropped future leaves the run's socket task and
/// its directory behind (the next start's recovery ends the run and sweeps).
pub struct Driver<L, S> {
    config: RunConfig,
    launcher: Arc<L>,
    raw: S,
    prices: Option<PriceBook>,
    runs: RunStore,
    decider: Arc<dyn Decider>,
    pr: Arc<dyn BranchPrs>,
    settings: Settings,
    capturing: Capturing,
    auth: RepoAuth,
    /// The runs whose session or capture could not be stopped: something may still write into their
    /// folders, until a settle or a discard has stopped it. Another process needs no such list, as a
    /// server's start removes every container.
    unstopped: Mutex<HashSet<RunId>>,
    /// The runs this process works on.
    running: Running,
    /// Cancelled when the server stops: every run ends with it.
    stopping: CancellationToken,
}

impl<L, S> Driver<L, S>
where
    L: Launcher + 'static,
    S: RawStreamStore + Clone + 'static,
{
    /// A driver. `decider` answers the workers' calls on their sockets, `pr` finds the pull request
    /// of an implementer's branch for the verdict (by repository and branch, never in the clone),
    /// `raw` keeps the CLI's raw output, `capturing` captures each run once its worker stopped.
    pub fn new(
        config: RunConfig,
        launcher: L,
        raw: S,
        runs: RunStore,
        decider: Arc<dyn Decider>,
        pr: Arc<dyn BranchPrs>,
        capturing: Capturing,
    ) -> Self {
        Self {
            config,
            launcher: Arc::new(launcher),
            raw,
            prices: None,
            runs,
            decider,
            pr,
            settings: Settings::default(),
            capturing,
            auth: RepoAuth::ambient(),
            unstopped: Mutex::default(),
            running: Running::default(),
            stopping: CancellationToken::new(),
        }
    }

    /// Prices for the runs' spend caps.
    #[must_use]
    pub fn with_prices(mut self, prices: PriceBook) -> Self {
        self.prices = Some(prices);
        self
    }

    /// Where the workers find their files, and which `loom` they start; the default is the
    /// image's own.
    #[must_use]
    pub fn with_settings(mut self, settings: Settings) -> Self {
        self.settings = settings;
        self
    }

    /// Signs in to the runs' repositories with `auth` instead of the machine's own credentials.
    #[must_use]
    pub fn with_git_auth(mut self, auth: RepoAuth) -> Self {
        self.auth = auth;
        self
    }

    /// Runs `plan` to its worker's end and returns how it ended, once that is stored.
    ///
    /// What the run left stays for [`Driver::settle`]; a run that needs no settling is closed and its
    /// data is removed.
    ///
    /// # Errors
    /// [`DriverError`] when the run cannot start or be prepared: then nothing of it is left. Storing its
    /// end is tried again until it works. Only a stop of the driver ends that: the record then stays
    /// open and the run's data stays, for whoever ends it.
    pub async fn run(&self, plan: RunPlan) -> Result<RunResult, DriverError> {
        self.run_with(plan, None).await
    }

    /// Like [`Driver::run`], with a [`StartHook`] that runs when the run is ready to start.
    ///
    /// # Errors
    /// As [`Driver::run`]; also when the hook fails.
    pub async fn run_with(
        &self,
        plan: RunPlan,
        started: Option<StartHook>,
    ) -> Result<RunResult, DriverError> {
        self.run_watched(plan, started, Arc::new(Unwatched)).await
    }

    /// Like [`Driver::run_with`], and tells `watch` how the run goes.
    ///
    /// # Errors
    /// As [`Driver::run_with`].
    pub async fn run_watched(
        &self,
        plan: RunPlan,
        started: Option<StartHook>,
        watch: Arc<dyn RunWatch>,
    ) -> Result<RunResult, DriverError> {
        let (recorded, watching) = watch::channel(Recorded::Pending);
        let spec = spec::run_spec(&plan, &self.settings);
        let shared = Arc::new(Shared {
            plan,
            config: self.config.clone(),
            settings: self.settings.clone(),
            runs: self.runs.clone(),
            decider: Arc::clone(&self.decider),
            recorded,
            state: Mutex::new(State::default()),
            started: Mutex::new(started),
            kit_auth: self.auth.components.clone(),
            running: self.running.clone(),
            watch: Arc::clone(&watch),
        });
        let repo_auth = self.auth.of(shared.plan.role).clone();
        // The runner removes the run directory when the run ends, before a capture could read the
        // clone: it keeps it, and this driver removes it once the run is captured or closed (unless
        // `keep_run_dirs`).
        let mut config = self.config.clone();
        config.keep_run_dirs = true;
        let launcher = PrepLauncher {
            inner: Arc::clone(&self.launcher),
            shared: Arc::clone(&shared),
        };
        let runner = Runner::new(config, launcher, self.raw.clone(), self.prices.clone())
            .with_git_auth(repo_auth, self.auth.components.clone());
        let (handle, rx) = runner.start(spec)?;
        let run = handle.id;
        let works_here = self.running.leaving(run);
        let events = events::store(self.runs.clone(), run, rx, watching, Arc::clone(&watch));
        let stored = tokio::spawn(events);
        let cancel = handle.canceller();
        // Should this future be dropped, no worker goes on without it.
        let _stop = cancel.clone().drop_guard();
        let joined = handle.ended();
        tokio::pin!(joined);
        let Ended {
            cause,
            stopped,
            worked,
        } = tokio::select! {
            ended = &mut joined => ended,
            () = self.stopping.cancelled() => {
                cancel.cancel();
                joined.await
            }
        };
        shared.settle();
        let seen = stored.await.unwrap_or_else(|e| {
            tracing::error!(%run, "the event writer failed: {e}");
            events::Seen::default()
        });
        let state = shared.take();
        if !stopped {
            self.note_unstopped(run);
        }
        let ended = if state.recorded {
            let end = RunEnd {
                stop_cause: cause.clone(),
                verdict: None,
                cli_version: seen.cli_version,
                image_id: seen.image_id,
                head_commit: None,
                worked,
            };
            self.store_end(run, &end, watch.as_ref()).await
        } else {
            Err(unprepared(&state, &cause))
        };
        drop(works_here);
        let recorded = state.recorded;
        cleanup(state).await;
        if !recorded {
            // Nothing of it is of use, not for debugging either, so `keep_run_dirs` does not keep it. It is
            // found by the run's id: a run that failed before its launcher was asked (a bad spec, a failed
            // clone) has noted no folder.
            let dir = run_dir(&self.config, run);
            capture::remove_folder(&dir, stopped, "run directory").await;
            self.remove_data(run, &shared.plan.repo_slug).await;
        }
        ended?;
        self.close_if_over(run).await?;
        Ok(RunResult { run, cause })
    }

    /// Closes a run that has just ended when nothing of it is to be settled (spec P05 §11.4): the
    /// worker failed it, or Loom ended a refiner or a slicer, which starts again.
    async fn close_if_over(&self, run: RunId) -> Result<(), DriverError> {
        let escalated = self.runs.escalated(run).await?;
        let row = self.runs.get(run).await?;
        let row = row.ok_or(StoreError::NoSuchRun { run })?;
        if outcome_of_ended(&row, escalated) == RunOutcome::Unsettled {
            return Ok(());
        }
        match self.discard(&row).await {
            // The run has ended all the same; the next pass closes it.
            Err(DriverError::Settle(fault)) => {
                tracing::warn!(%run, "the run may still go on, so it is not closed yet: {fault}");
                Ok(())
            }
            other => other,
        }
    }

    /// The runs this process works on: from before their record is written until their end is stored.
    /// Whoever compares them with the open records reads the records first.
    pub fn running(&self) -> HashSet<RunId> {
        self.running.now()
    }

    /// Cancels every run that runs or starts in this driver from now on: the server stops, and no
    /// worker may go on with nobody watching its caps. A cancelled run is not counted (R-e).
    pub fn stop(&self) {
        self.stopping.cancel();
    }

    /// Opens Loom's inspection repository of the repository `slug` (`owner/name`), under the
    /// server's capture caps: where a step pushes from when it has no run's capture (a retry's
    /// lease-guarded reset).
    ///
    /// # Errors
    /// [`InspectError`] when the slug is not `owner/name` or the repository cannot be opened.
    pub async fn inspection(&self, slug: &str) -> Result<InspectRepo, InspectError> {
        Ok(inspection(&self.config.data_dir, slug)
            .await?
            .with_limits(self.capturing.config().limits))
    }

    /// Closes the run `row` and removes what is left of it: its clone (unless `keep_run_dirs`),
    /// its capture folder and its refs in the inspection repository. Called once its work is pushed or
    /// dropped. It is closed first: a crash in between leaves data of a closed run, which the sweep at
    /// the next start removes. What cannot be removed is logged and left to that sweep too.
    ///
    /// What of the run could not be stopped before is removed first: nothing else would do it once the
    /// run is closed.
    ///
    /// # Errors
    /// [`DriverError::Settle`] when something of the run may still go on, [`DriverError::Store`] when it
    /// cannot be closed; the run and its data stay as they are then.
    pub async fn discard(&self, row: &RunRow) -> Result<(), DriverError> {
        self.stop_leftovers(row.id).await?;
        self.runs.close(row.id).await?;
        self.remove_data(row.id, &row.inputs.repo.slug).await;
        Ok(())
    }

    /// Removes everything of the run, which worked in the repository `slug`, that Loom keeps outside the
    /// database.
    async fn remove_data(&self, run: RunId, slug: &str) {
        self.remove_clone(run).await;
        let folder = capture::folder(&self.config.data_dir, run);
        capture::remove_folder(&folder, self.is_stopped(run), "capture folder").await;
        let dropped = async {
            let repo = self.inspection(slug).await?;
            repo.drop_run(run).await
        };
        if let Err(e) = dropped.await {
            tracing::warn!(%run, "cannot drop the run's refs: {e}");
        }
    }

    /// Removes the run directory, unless the configuration keeps it.
    async fn remove_clone(&self, run: RunId) {
        if !self.config.keep_run_dirs {
            let dir = run_dir(&self.config, run);
            capture::remove_folder(&dir, self.is_stopped(run), "run directory").await;
        }
    }

    /// How a repository that a run of `role` works in is fetched.
    fn remote_of(&self, role: Role) -> Remote {
        Remote::signed_in(self.auth.of(role).clone())
    }

    fn note_unstopped(&self, run: RunId) {
        self.unstopped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(run);
    }

    fn note_stopped(&self, run: RunId) {
        self.unstopped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&run);
    }

    /// Whether nothing of the run may still write into its folders.
    fn is_stopped(&self, run: RunId) -> bool {
        !self
            .unstopped
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&run)
    }
}

/// Why the run that left `state` was never recorded; it ended with `cause`.
fn unprepared(state: &State, cause: &StopCause) -> DriverError {
    match &state.error {
        Some(PrepareError::Fault(fault)) => DriverError::Prepare(fault.clone()),
        Some(PrepareError::Record { what, source }) => DriverError::Record {
            what,
            source: Arc::clone(source),
        },
        None => never_recorded(cause),
    }
}

/// Why a run that ended with `cause` was never recorded, when the preparation named no reason: the
/// runner's own fault (the clone, the kit, the launcher), or a cancel.
fn never_recorded(cause: &StopCause) -> DriverError {
    match cause {
        StopCause::Loom { fault, .. } => DriverError::Prepare(fault.clone()),
        StopCause::Cancelled => DriverError::Cancelled,
        StopCause::Completed
        | StopCause::Failed { .. }
        | StopCause::Cap(_)
        | StopCause::NoPrice { .. }
        | StopCause::RateLimited { .. }
        | StopCause::AuthFailed => DriverError::Prepare(Fault::new(
            Place::Host,
            "the run ended before it was prepared",
        )),
    }
}

/// Loom's inspection repository of `slug` (`owner/name`), made when it is not there.
async fn inspection(data_dir: &Path, slug: &str) -> Result<InspectRepo, InspectError> {
    let repo = RepoId::from_str(slug)
        .map_err(|e| InspectError::Name(format!("repository {slug:?}: {e}")))?;
    InspectRepo::open(data_dir, &repo).await
}

/// Stops the run's socket server and removes the socket and the planning copy.
async fn cleanup(state: State) {
    if let Some((cancel, task)) = state.serve {
        cancel.cancel();
        if let Err(e) = task.await {
            tracing::warn!("the decider socket's task failed: {e}");
        }
    }
    if let Some(dir) = state.run_dir {
        let socket = dir.join("decider.sock");
        if let Err(e) = std::fs::remove_file(&socket)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(socket = %socket.display(), "cannot remove the decider socket: {e}");
        }
        plan_copy::discard(&dir.join("plan"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-05.4
    #[test]
    fn a_run_that_was_never_recorded_says_why_by_its_end() {
        let fault = Fault::new(Place::Repository { repo: "o/n".into() }, "the clone failed");
        let loom_s = StopCause::Loom {
            fault: fault.clone(),
            worked: false,
        };
        let told = never_recorded(&loom_s);
        assert!(matches!(told, DriverError::Prepare(f) if f == fault));
        assert!(matches!(
            never_recorded(&StopCause::Cancelled),
            DriverError::Cancelled
        ));
        // A worker cannot have ended before it was prepared: whatever that is, it is Loom's own.
        let odd = never_recorded(&StopCause::Completed);
        assert!(matches!(odd, DriverError::Prepare(f) if f.place == Place::Host));
    }

    // Umbrella 3.2: the planning token reads the planning repo and nothing else.
    #[test]
    fn a_slicer_s_repository_is_read_with_the_planning_token_and_every_other_with_the_workers() {
        let auth = RepoAuth {
            planning: GitAuth::with_token_var("PLANNING"),
            components: GitAuth::with_token_var("WORKERS"),
        };
        for (role, var) in [
            (Role::Slicer, "PLANNING"),
            (Role::Refiner, "WORKERS"),
            (Role::Implementer, "WORKERS"),
        ] {
            assert!(format!("{:?}", auth.of(role)).contains(var), "{role}");
        }
    }
}
