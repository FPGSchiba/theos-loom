//! The run driver (spec §5.4): runs one worker run from the planning copy to the verdict.
//!
//! [`Driver::run`] starts the run through P03's runner. The run's files (planning copy, brief,
//! socket, `commit-msg` hook) are made right after the runner made the run's id and clone, by the
//! launcher wrapper in `prepare`; the run's record is written there too. Events go into
//! `run_events` while the run goes on (`events`). When it ends the driver stores its end and
//! stop cause and runs the capture (`capture`): the clone is data from then on (decision 0058).
//! The verdict is computed from the capture in Loom's inspection repository and the run's decider
//! calls (`judge`) and stored; a completed run without a stored verdict was not judged, which the
//! facts read as Loom's interruption, never as the run's failure (R-e). The socket and the planning copy are removed. Nothing on the host
//! reads the clone after its capture, so the run directory (the clone) is removed then, unless the
//! configuration keeps run directories for debugging (`keep_run_dirs`). The capture stays for the
//! finish step, which pushes from Loom's repository; [`Driver::discard`] removes it and the run's
//! refs.
//!
//! Unix only: the decider's socket is a Unix socket.

mod capture;
mod events;
mod faults;
mod judge;
mod plan_copy;
mod prepare;
mod spec;

use std::collections::HashMap;
use std::path::Path;
use std::str::FromStr;
use std::sync::{Arc, Mutex, PoisonError};

use loom_core::decider::{BoxFuture, Decider};
use loom_core::fault::{Fault, Place};
use loom_core::kit::{Brief, Role};
use loom_core::run::{RawStreamStore, RunId, StopCause};
use loom_core::state::ItemRef;
use loom_run::caps::Caps;
use loom_run::check::CheckError;
use loom_run::config::{KitRef, RunConfig};
use loom_run::launcher::Launcher;
use loom_run::prices::PriceBook;
use loom_run::runner::{Ended, RunError, Runner};
use loom_run::workspace::run_dir;
use loom_store::StoreError;
use loom_store::runs::{DeciderCall, RunEnd, RunStore};
use thiserror::Error;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use loom_gate::repo::RepoId;

use crate::git_auth::GitAuth;
use crate::inspect::{InspectError, InspectRepo};
use crate::poll::PlanningClone;
use crate::verdict::{BranchPrs, Check, Finding, Report};
use events::Recorded;
use prepare::{PrepLauncher, PrepareError, Shared, State};

pub use capture::{Captured, Capturing, RunCapturer};
pub use spec::{ENV_LOG, ENV_SOCKET, Placement, Settings};

/// What a caller does at the moment a run has its id and its files and is about to be recorded
/// and started: the step moves its item into the role's working state with the run's id as the
/// cause. When it fails the run does not start and [`Driver::run_with`] fails with
/// [`DriverError::Prepare`].
pub type StartHook = Box<dyn FnOnce(RunId) -> BoxFuture<'static, Result<(), String>> + Send>;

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

/// How a run ended.
///
/// Its capture stays: the caller pushes from it ([`Driver::captured`]) when the run's work is to be
/// kept, and in every case hands the result's run to [`Driver::discard`] when it is done with it.
#[derive(Debug, Clone)]
pub struct RunResult {
    /// The run.
    pub run: RunId,
    /// Why it ended.
    pub cause: StopCause,
    /// The verdict on the run's work; only a run that completed has one.
    pub report: Option<Report>,
    /// Whether the decider escalated a call of the run to a human.
    pub escalated: bool,
    /// The run's head commit at the end, as its capture brought it.
    pub head: Option<String>,
    /// The brief the run got.
    pub brief: Brief,
}

impl RunResult {
    /// Whether the run completed and its verdict found nothing undone.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.report.as_ref().is_some_and(Report::passed)
    }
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
    /// The run's record could not be read, or written after the run ended.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The run's record could not be written while it was prepared: the database has no place
    /// (spec P05 §11.2), so this is no [`DriverError::Prepare`] fault.
    #[error("the run's record could not be written: {0}")]
    Record(String),
    /// The driver was stopped before the run was prepared.
    #[error("the run was cancelled before it was prepared")]
    Cancelled,
    /// The verdict could not be made.
    #[error("the verdict could not be made: {0}")]
    Verdict(#[from] CheckError),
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
/// its directory behind (the next start's `Workspace::sweep` removes the directory).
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
    /// The captures of the runs whose finish is not done.
    captured: Mutex<HashMap<RunId, Captured>>,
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
            captured: Mutex::new(HashMap::new()),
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

    /// Runs `plan` to its end and returns how it ended.
    ///
    /// The run's capture is kept (see [`Driver::discard`]); the clone is removed once captured,
    /// unless `keep_run_dirs`. When this fails nothing of the run is left, except what its record
    /// says.
    ///
    /// # Errors
    /// [`DriverError`] when the run cannot start or be prepared, its record cannot be written, or
    /// the verdict cannot be made (the run's end is stored first).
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
        });
        let repo_auth = self.auth.of(shared.plan.role).clone();
        // The runner removes the run directory when the run ends, before the capture could read
        // the clone: it keeps it, and this driver removes it once the run is captured (unless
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
        let stored = tokio::spawn(events::store(self.runs.clone(), run, rx, watching));
        let cancel = handle.canceller();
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
        let finished = self
            .finish(run, &shared.plan, &cause, worked, &seen, &state)
            .await;
        cleanup(state).await;
        if finished.is_err() || !self.config.keep_run_dirs {
            // By the run's id, not by what the preparation noted: a run that failed before its
            // launcher was asked (a bad spec, a failed clone) has noted nothing, and the runner
            // keeps run directories for this driver. Nothing reads the clone after the capture.
            capture::remove_folder(&run_dir(&self.config, run), stopped, "run directory").await;
        }
        if finished.is_err() {
            self.release(run).await;
            if let Ok(repo) = self.inspection(&shared.plan.repo_slug).await
                && let Err(e) = repo.drop_run(run).await
            {
                tracing::warn!(%run, "cannot drop the run's refs: {e}");
            }
        }
        finished
    }

    /// The end of the run: its verdict, its stored end, its result.
    async fn finish(
        &self,
        run: RunId,
        plan: &RunPlan,
        cause: &StopCause,
        worked: bool,
        seen: &events::Seen,
        state: &State,
    ) -> Result<RunResult, DriverError> {
        match &state.error {
            Some(PrepareError::Fault(fault)) => return Err(DriverError::Prepare(fault.clone())),
            Some(PrepareError::Record(why)) => return Err(DriverError::Record(why.clone())),
            None => {}
        }
        let Some(brief) = state.brief.clone() else {
            // The runner's own fault (the clone, the kit, the launcher) when it named one.
            return Err(match cause {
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
            });
        };
        let taken = self.capture(run, plan, cause, state).await;
        let (cause, head, captured, failed) = match taken {
            Taken::Captured(captured) => (
                cause.clone(),
                Some(captured.refs().head.clone()),
                Some(captured),
                None,
            ),
            Taken::None => (cause.clone(), None, None, None),
            Taken::Failed(what) => (
                StopCause::Failed { exit_code: None },
                None,
                None,
                Some(what),
            ),
        };
        // Kept from here on, so that an error below still has `release` remove it.
        if let Some(captured) = &captured {
            self.captured
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(run, (**captured).clone());
        }
        // The end is stored before anything that can fail: a run whose end is not stored stays
        // open, and an open record of this server reads as running for ever. Its verdict follows.
        self.end_run(run, &cause, worked, seen, head.clone())
            .await?;
        let calls = self.runs.calls(run).await?;
        let escalated = calls.iter().any(DeciderCall::escalated);
        let report = match (&captured, failed) {
            (_, Some(what)) => Some(Report {
                failures: vec![Finding::new(Check::Capture, what)],
                notes: Vec::new(),
            }),
            (Some(captured), None) if cause == StopCause::Completed => {
                let prs = self.pr.as_ref();
                match judge::verdict(&self.capturing, plan, &brief, captured, &calls, prs).await {
                    Ok(report) => Some(report),
                    // An escalation needs no verdict: its checkpoint is pushed and a person looks.
                    Err(error) if escalated => {
                        tracing::warn!(%run, %error, "an escalated run could not be judged");
                        None
                    }
                    Err(error) => return Err(error.into()),
                }
            }
            _ => None,
        };
        if let Some(report) = &report {
            let value = serde_json::to_value(report).map_err(|e| StoreError::Corrupt {
                item: format!("run {run}"),
                detail: e.to_string(),
            })?;
            self.runs.set_verdict(run, &value).await?;
        }
        Ok(RunResult {
            run,
            cause,
            report,
            escalated,
            head,
            brief,
        })
    }

    /// Stores the end of the run.
    async fn end_run(
        &self,
        run: RunId,
        cause: &StopCause,
        worked: bool,
        seen: &events::Seen,
        head: Option<String>,
    ) -> Result<(), DriverError> {
        self.runs
            .end(
                run,
                &RunEnd {
                    stop_cause: cause.clone(),
                    verdict: None,
                    cli_version: seen.cli_version.clone(),
                    image_id: seen.image_id.clone(),
                    head_commit: head,
                    worked,
                },
            )
            .await?;
        Ok(())
    }

    /// Captures the run's clone, whose worker has stopped, into Loom's inspection repository.
    ///
    /// Only a run that completed is failed by a capture that cannot be used (R-y, C-6); a run that
    /// ended any other way keeps its own cause and has no head commit, whatever the capture did.
    async fn capture(&self, run: RunId, plan: &RunPlan, cause: &StopCause, state: &State) -> Taken {
        let (Some(worker), Some(base)) = (&state.worker, &state.base) else {
            return Taken::None;
        };
        if *cause == StopCause::Cancelled {
            // Loom stopped it: its work is not judged or pushed, and the server is going down.
            return Taken::None;
        }
        let completed = *cause == StopCause::Completed;
        match self
            .capturing
            .take(&self.config.data_dir, run, plan, worker, base)
            .await
        {
            Ok(captured) => Taken::Captured(Box::new(captured)),
            Err(failure) => {
                let who = if failure.loom {
                    "Loom's or the host's"
                } else {
                    "the worker's"
                };
                tracing::error!(%run, completed, "the capture failed, {who} fault: {}", failure.what);
                if completed {
                    Taken::Failed(failure.what)
                } else {
                    Taken::None
                }
            }
        }
    }

    /// Cancels every run that runs or starts in this driver from now on: the server stops, and no
    /// worker may go on with nobody watching its caps. A cancelled run is not counted (R-e).
    pub fn stop(&self) {
        self.stopping.cancel();
    }

    /// The capture of `run`, while its finish is not done; `None` after a restart.
    #[must_use]
    pub fn captured(&self, run: RunId) -> Option<Captured> {
        self.captured
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&run)
            .cloned()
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

    /// Removes the run's capture: its folder and its refs in the inspection repository. Every
    /// result must be passed here once its work is pushed or dropped; a run that failed with an
    /// error has already been removed. The clone went right after the capture (unless
    /// `keep_run_dirs`, which keeps it for debugging).
    pub async fn discard(&self, run: RunId) {
        self.release(run).await;
    }

    /// Drops the run's refs and removes its capture folder.
    async fn release(&self, run: RunId) {
        let captured = self
            .captured
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&run);
        let Some(captured) = captured else { return };
        if let Err(e) = captured.repo().drop_run(run).await {
            tracing::warn!(%run, "cannot drop the run's refs: {e}");
        }
        capture::remove_folder(&captured.capture().dir, true, "capture folder").await;
    }
}

/// Loom's inspection repository of `slug` (`owner/name`), made when it is not there.
async fn inspection(data_dir: &Path, slug: &str) -> Result<InspectRepo, InspectError> {
    let repo = RepoId::from_str(slug)
        .map_err(|e| InspectError::Name(format!("repository {slug:?}: {e}")))?;
    InspectRepo::open(data_dir, &repo).await
}

/// What came of the capture of a run.
enum Taken {
    /// The run is captured and its bundle fetched.
    Captured(Box<Captured>),
    /// There is no capture: the worker never started, or the run did not complete and its
    /// capture failed.
    None,
    /// A run that completed could not be captured, whoever's fault: the run fails with this text,
    /// `capture: <what>`, and uses its retry (ruling C-6).
    Failed(String),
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
