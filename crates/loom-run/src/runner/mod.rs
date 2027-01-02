//! The runner (spec §5.3): prepares a run, starts the CLI through a [`Launcher`], reads its
//! stream, enforces the caps and stop causes, and cleans up. Events go out on a channel; the
//! caller gets a [`RunHandle`] to cancel the run or wait for its end.
//!
//! The run is split by step: `run` holds the run's state and its start, `watch` the read loop
//! with the caps, and `end` the one path every run ends through.

mod end;
mod run;
mod watch;

use std::sync::Arc;
use std::time::Duration;

use loom_core::fault::{Fault, Place};
use loom_core::run::{RawStreamStore, RunEvent, RunId, StopCause};
use thiserror::Error;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::config::{RunConfig, RunSpec};
use crate::git_auth::GitAuth;
use crate::launcher::Launcher;
use crate::prices::PriceBook;

use run::Run;

/// Events buffered for the caller before the run waits for it to read.
const EVENT_BUFFER: usize = 1024;

/// A run could not be started.
#[derive(Debug, Error)]
pub enum RunError {
    /// `start` was called outside a Tokio runtime.
    #[error("a run needs a Tokio runtime")]
    NoRuntime,
}

/// Starts runs with one configuration, launcher, raw stream store and price book.
#[derive(Debug)]
pub struct Runner<L, S> {
    config: Arc<RunConfig>,
    launcher: Arc<L>,
    store: Arc<S>,
    prices: Option<Arc<PriceBook>>,
    limits: PreludeLimits,
    repo_auth: GitAuth,
    kit_auth: GitAuth,
}

/// How long the commands before the run may take: a hung `claude update` must not hold the run
/// (R-f). Without a wall-time cap nothing else bounds them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreludeLimits {
    /// `claude update`; past it, the update counts as failed and the run goes on.
    pub update: Duration,
    /// `claude --version`; past it, the run ends as `Failed`.
    pub version: Duration,
}

impl Default for PreludeLimits {
    /// Five minutes for the update (a download), thirty seconds for the version.
    fn default() -> Self {
        Self {
            update: Duration::from_secs(300),
            version: Duration::from_secs(30),
        }
    }
}

impl<L, S> Runner<L, S>
where
    L: Launcher + 'static,
    S: RawStreamStore + 'static,
{
    /// A runner. Without `prices`, a run with a spend cap stops with `NoPrice` (R-g) and no
    /// spend is cross-checked.
    ///
    /// It registers `<data_dir>/runs` as the runs root of this process (spec §10.7 point 2): from
    /// now on no git of [`crate::git`] and no read of [`crate::jsonl`] touches a run's clone; only
    /// [`crate::UnstartedClone::git`] does, before the worker starts.
    #[must_use]
    pub fn new(config: RunConfig, launcher: L, store: S, prices: Option<PriceBook>) -> Self {
        crate::workspace::guard_runs_root(&config);
        Self {
            config: Arc::new(config),
            launcher: Arc::new(launcher),
            store: Arc::new(store),
            prices: prices.map(Arc::new),
            limits: PreludeLimits::default(),
            repo_auth: GitAuth::ambient(),
            kit_auth: GitAuth::ambient(),
        }
    }

    /// Signs in to the runs' repository with `repo` and to the kit's with `kit`, instead of the
    /// machine's own credentials, when it fetches them on the host.
    #[must_use]
    pub fn with_git_auth(mut self, repo: GitAuth, kit: GitAuth) -> Self {
        self.repo_auth = repo;
        self.kit_auth = kit;
        self
    }

    /// Replaces the [`PreludeLimits`]; the defaults suit real runs, tests use shorter ones.
    #[must_use]
    pub fn with_prelude_limits(mut self, limits: PreludeLimits) -> Self {
        self.limits = limits;
        self
    }

    /// Starts a run of `spec` in the background. Its events arrive on the receiver, the last
    /// one `RunEnded`; the receiver must be read, or the run waits for it. The one exception:
    /// should the run's task panic, the channel closes without `RunEnded`, and
    /// [`RunHandle::join`] returns a fault of the host's with `worked` set (whether the worker had
    /// begun is unknown, so it counts as if it had).
    ///
    /// # Errors
    /// [`RunError::NoRuntime`] outside a Tokio runtime.
    pub fn start(&self, spec: RunSpec) -> Result<(RunHandle, mpsc::Receiver<RunEvent>), RunError> {
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| RunError::NoRuntime)?;
        let id = RunId::new();
        let cancel = CancellationToken::new();
        let (events, rx) = mpsc::channel(EVENT_BUFFER);
        let run = Run::new(id, spec, self, events);
        let task = runtime.spawn(run.drive(cancel.clone()));
        Ok((RunHandle { id, cancel, task }, rx))
    }
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ended {
    /// Why.
    pub cause: StopCause,
    /// Whether nothing of its session is left running. When it could not be stopped, its worker may
    /// still write into the run's directory ([`crate::remove_run_tree`]).
    pub stopped: bool,
    /// Whether a real assistant message had come: the worker had begun to work.
    pub worked: bool,
}

/// The handle of a started run.
#[derive(Debug)]
pub struct RunHandle {
    /// The run's id.
    pub id: RunId,
    cancel: CancellationToken,
    task: JoinHandle<Ended>,
}

impl RunHandle {
    /// Cancels the run; it ends with `Cancelled` unless it has already ended.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// The token that cancels the run, for a caller that waits for it in [`RunHandle::join`].
    #[must_use]
    pub fn canceller(&self) -> CancellationToken {
        self.cancel.clone()
    }

    /// Waits for the run to end and returns its cause.
    pub async fn join(self) -> StopCause {
        self.ended().await.cause
    }

    /// Waits for the run to end and returns how it did.
    pub async fn ended(self) -> Ended {
        self.task.await.unwrap_or_else(|error| {
            tracing::error!(%error, run = %self.id, "the run's task failed");
            Ended {
                cause: StopCause::Loom {
                    fault: Fault::new(Place::Host, format!("the run's task failed: {error}")),
                    worked: true,
                },
                // Nobody stopped the session.
                stopped: false,
                worked: true,
            }
        })
    }
}
