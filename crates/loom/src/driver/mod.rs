//! The run driver (spec §5.4): runs one worker run from the planning copy to the verdict.
//!
//! [`Driver::run`] starts the run through P03's runner. The run's files (planning copy, brief,
//! socket, `commit-msg` hook) are made right after the runner made the run's id and clone, by the
//! launcher wrapper in `prepare`; the run's record is written there too. Events go into
//! `run_events` while the run goes on (`events`). When it ends the driver stores its end and
//! stop cause, computes the verdict from the run's clone and its decider calls and stores it, and
//! removes the socket and the planning copy. The clone stays, for the step that pushes from it;
//! [`Driver::discard`] removes it.
//!
//! Unix only: the decider's socket is a Unix socket.

mod events;
mod plan_copy;
mod prepare;
mod spec;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use loom_core::decider::{BoxFuture, Decider};
use loom_core::kit::{Brief, Role};
use loom_core::run::{RawStreamStore, RunId, StopCause};
use loom_core::state::ItemRef;
use loom_run::caps::Caps;
use loom_run::check::CheckError;
use loom_run::config::{KitRef, RunConfig};
use loom_run::launcher::Launcher;
use loom_run::prices::PriceBook;
use loom_run::runner::{RunError, Runner};
use loom_run::workspace::run_dir;
use loom_store::StoreError;
use loom_store::runs::{DeciderCall, RunEnd, RunStore};
use thiserror::Error;
use tokio::sync::watch;

use crate::verdict::{self, BranchPrs, Evidence, OfBranch, Report};
use events::Recorded;
use prepare::{PrepLauncher, Shared, State};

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
    pub planning: PathBuf,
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
    /// The run's caps.
    pub caps: Caps,
    /// The model, or the CLI's default.
    pub model: Option<String>,
}

/// How a run ended.
///
/// Its clone stays on disk: the caller pushes from [`RunResult::work`] when the run's work is to be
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
    /// The run's clone, still on disk for the step that pushes from it; see [`Driver::discard`].
    pub work: PathBuf,
    /// The clone's head commit at the end.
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
    Prepare(String),
    /// The run's record could not be written or read.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The verdict could not be made.
    #[error("the verdict could not be made: {0}")]
    Verdict(#[from] CheckError),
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
}

impl<L, S> Driver<L, S>
where
    L: Launcher + 'static,
    S: RawStreamStore + Clone + 'static,
{
    /// A driver. `decider` answers the workers' calls on their sockets, `pr` finds the pull request
    /// of an implementer's branch for the verdict (by repository and branch, never in the clone),
    /// `raw` keeps the CLI's raw output.
    pub fn new(
        config: RunConfig,
        launcher: L,
        raw: S,
        runs: RunStore,
        decider: Arc<dyn Decider>,
        pr: Arc<dyn BranchPrs>,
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

    /// Runs `plan` to its end and returns how it ended.
    ///
    /// The run's clone is kept (see [`Driver::discard`]); when this fails nothing of the run is
    /// left, except what its record says.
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
        });
        // The clone must outlive the run: the verdict and the push read it.
        let mut config = self.config.clone();
        config.keep_run_dirs = true;
        let launcher = PrepLauncher {
            inner: Arc::clone(&self.launcher),
            shared: Arc::clone(&shared),
        };
        let runner = Runner::new(config, launcher, self.raw.clone(), self.prices.clone());
        let (handle, rx) = runner.start(spec)?;
        let run = handle.id;
        let stored = tokio::spawn(events::store(self.runs.clone(), run, rx, watching));
        let cause = handle.join().await;
        shared.settle();
        let seen = stored.await.unwrap_or_else(|e| {
            tracing::error!(%run, "the event writer failed: {e}");
            events::Seen::default()
        });
        let state = shared.take();
        let finished = self.finish(run, &shared.plan, &cause, &seen, &state).await;
        cleanup(state).await;
        if finished.is_err() {
            // By the run's id, not by what the preparation noted: a run that failed before its
            // launcher was asked (a bad spec, a failed clone) has noted nothing, and the runner
            // keeps run directories for this driver.
            discard_dir(&run_dir(&self.config, run));
        }
        finished
    }

    /// The end of the run: its verdict, its stored end, its result.
    async fn finish(
        &self,
        run: RunId,
        plan: &RunPlan,
        cause: &StopCause,
        seen: &events::Seen,
        state: &State,
    ) -> Result<RunResult, DriverError> {
        if let Some(error) = &state.error {
            return Err(DriverError::Prepare(error.clone()));
        }
        let (Some(work), Some(brief)) = (state.work.clone(), state.brief.clone()) else {
            return Err(DriverError::Prepare(
                "the run ended before it was prepared".to_owned(),
            ));
        };
        let head = loom_run::clone_git::run_str(&work, None, &["rev-parse", "HEAD"])
            .await
            .ok();
        // The end is stored before anything that can fail: a run whose end is not stored stays
        // open, and an open record of this server reads as running for ever. Its verdict follows.
        self.runs
            .end(
                run,
                &RunEnd {
                    stop_cause: cause.clone(),
                    verdict: None,
                    cli_version: seen.cli_version.clone(),
                    image_id: seen.image_id.clone(),
                    head_commit: head.clone(),
                },
            )
            .await?;
        let calls = self.runs.calls(run).await?;
        let escalated = calls.iter().any(DeciderCall::escalated);
        let report = if *cause == StopCause::Completed {
            let report = self.verdict(plan, &brief, &work, &calls).await?;
            let value = serde_json::to_value(&report).map_err(|e| StoreError::Corrupt {
                item: format!("run {run}"),
                detail: e.to_string(),
            })?;
            self.runs.set_verdict(run, &value).await?;
            Some(report)
        } else {
            None
        };
        Ok(RunResult {
            run,
            cause: cause.clone(),
            report,
            escalated,
            work,
            head,
            brief,
        })
    }

    /// The verdict on the work of the run of `plan` in `work`, from the run's recorded decider
    /// calls; its pull request is the one of the plan's branch of the plan's repository.
    async fn verdict(
        &self,
        plan: &RunPlan,
        brief: &Brief,
        work: &Path,
        calls: &[DeciderCall],
    ) -> Result<Report, CheckError> {
        let role = plan.role;
        // A slicer's brief names its output folder as the worker sees it; the check runs here.
        let mut brief = brief.clone();
        if role == Role::Slicer {
            brief.output_dir = Some(work.display().to_string());
        }
        verdict::verdict(
            role,
            &brief,
            work,
            &Evidence::from_calls(&plan.item.key, calls),
            &OfBranch {
                prs: self.pr.as_ref(),
                repo: &plan.repo_slug,
                branch: &plan.branch,
            },
        )
        .await
    }

    /// The clone of `run`: where [`RunResult::work`] points, for a step that runs after a restart.
    #[must_use]
    pub fn work_dir(&self, run: RunId) -> PathBuf {
        run_dir(&self.config, run).join("work")
    }

    /// Removes the run directory (the clone) of a [`RunResult`], unless the configuration keeps run
    /// directories (`keep_run_dirs`). Every result must be passed here once its work is pushed or
    /// dropped; a run that failed with an error has already been removed.
    pub fn discard(&self, run: RunId) {
        if !self.config.keep_run_dirs {
            discard_dir(&run_dir(&self.config, run));
        }
    }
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

/// Removes a run's directory; one that is not there is fine.
fn discard_dir(dir: &Path) {
    if let Err(e) = std::fs::remove_dir_all(dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(dir = %dir.display(), "cannot remove the run directory: {e}");
    }
}
