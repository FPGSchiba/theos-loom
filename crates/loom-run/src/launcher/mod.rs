//! The process seam (R-p): how the runner starts the CLI. A container launcher
//! (`PodmanLauncher`, Linux only) and a local-process launcher implement it; the runner only
//! sees a [`Session`] that runs commands and can be stopped.

mod child;
mod local;
#[cfg(target_os = "linux")]
mod podman;

use std::collections::BTreeMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use loom_core::fault::Fault;
use loom_core::run::{RunEvent, RunId};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;

use crate::config::Mount;
use crate::worker_clone::{UnstartedClone, WorkerClone};

pub use local::LocalLauncher;
#[cfg(target_os = "linux")]
pub use podman::PodmanLauncher;

/// A boxed, sendable future, for the object-safe [`Session`].
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// A byte stream an [`Exec`] writes.
pub type Pipe = Box<dyn AsyncRead + Send + Unpin>;

/// Starting or driving a session failed.
#[derive(Debug, Error)]
pub enum LaunchError {
    /// A process could not be started.
    #[error("could not start {program}: {source}")]
    Spawn {
        /// The program.
        program: String,
        /// The operating system's error.
        #[source]
        source: std::io::Error,
    },
    /// Waiting for a process failed.
    #[error("waiting for the process failed: {0}")]
    Wait(#[source] std::io::Error),
    /// Podman does not run rootless; the run refuses to start (spec §5.3 step 1).
    #[error("podman does not run rootless; a run never starts as root")]
    NotRootless,
    /// A Podman call failed.
    #[cfg(target_os = "linux")]
    #[error(transparent)]
    Podman(#[from] crate::podman::PodmanError),
    /// The session was stopped; it runs nothing more.
    #[error("the session is stopped")]
    Stopped,
    /// A fault the caller of the launcher has already placed (the preparation of a run, which
    /// wraps the real launcher); the runner passes it on unchanged (spec P05 §11.6).
    #[error("{}", .0.what)]
    Fault(Fault),
    /// Any other failure of the launcher.
    #[error("{0}")]
    Other(String),
}

/// What a launcher needs to start the session of one run. It holds the run's clone, so a
/// launcher takes it by value: the clone starts with the session.
#[derive(Debug)]
pub struct LaunchContext {
    /// The run.
    pub run: RunId,
    /// The run's clone, the CLI's working directory. The launcher starts it
    /// ([`UnstartedClone::start`]) right before the worker; a wrapping launcher may set it up
    /// with [`UnstartedClone::git`] before it passes the context on.
    pub workspace: UnstartedClone,
    /// The kit's checkout.
    pub kit: PathBuf,
    /// Names of environment variables to pass on from Loom's environment; never their values.
    pub env: Vec<String>,
    /// Variables to set by value (a run's `env`); never secrets.
    pub vars: BTreeMap<String, String>,
    /// Extra mounts, always read-only. The local launcher has no container and ignores them.
    pub mounts: Vec<Mount>,
}

/// Starts sessions.
pub trait Launcher: Send + Sync {
    /// Starts the session of one run; its clone becomes the session's [`WorkerClone`].
    fn start(
        &self,
        ctx: LaunchContext,
    ) -> impl Future<Output = Result<Box<dyn Session>, LaunchError>> + Send;

    /// Removes everything this launcher may have created for `run` (containers, networks, ...).
    /// The runner calls it when a start failed or was cancelled before it returned a session,
    /// so nothing half-started is left. It must succeed when nothing of `run` exists.
    fn abort(&self, run: RunId) -> impl Future<Output = Result<(), LaunchError>> + Send;
}

/// The place a run's commands run in (a container, or the local machine), alive until stopped.
pub trait Session: Send {
    /// Runs the CLI with `args`; `stdin` is written to its standard input, which is closed
    /// after it (no `stdin`: an empty standard input).
    fn exec<'a>(
        &'a mut self,
        args: &'a [String],
        stdin: Option<String>,
    ) -> BoxFuture<'a, Result<Exec, LaunchError>>;

    /// Ends every command of the session and the session itself; waits until they are gone.
    fn stop(&mut self) -> BoxFuture<'_, Result<(), LaunchError>>;

    /// Events the session itself produces, besides the CLI's stream: the proxy's `Egress`
    /// events. The runner takes them once, right after the start, and passes each on until
    /// the channel closes, which it does once [`Session::stop`] ended. None by default.
    fn take_events(&mut self) -> Option<mpsc::Receiver<RunEvent>> {
        None
    }

    /// The run's clone, started: what the capture of the run takes once the session stopped.
    fn worker_clone(&self) -> &WorkerClone;

    /// The image the session runs, when it has one.
    fn image_id(&self) -> Option<String>;

    /// The kit's directory as the CLI sees it (for `--plugin-dir`).
    fn kit_dir(&self) -> String;
}

/// One running command: its two output streams and its end.
pub struct Exec {
    /// Standard output.
    pub stdout: Pipe,
    /// Standard error.
    pub stderr: Pipe,
    /// Resolves to the exit code when the command ends (`None` when it had none, such as when
    /// it was killed).
    pub exit: BoxFuture<'static, Result<Option<i32>, LaunchError>>,
}

impl std::fmt::Debug for Exec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Exec").finish_non_exhaustive()
    }
}

/// What a command printed, and its exit code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collected {
    /// The exit code, when the command had one.
    pub code: Option<i32>,
    /// Everything it wrote to standard output.
    pub stdout: Vec<u8>,
    /// Everything it wrote to standard error.
    pub stderr: Vec<u8>,
}

impl Exec {
    /// Waits for the command to end and collects both its outputs.
    ///
    /// # Errors
    /// [`LaunchError::Wait`] when an output cannot be read; the exit's own error otherwise.
    pub async fn collect(mut self) -> Result<Collected, LaunchError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let (out, err, code) = tokio::join!(
            self.stdout.read_to_end(&mut stdout),
            self.stderr.read_to_end(&mut stderr),
            self.exit,
        );
        out.map_err(LaunchError::Wait)?;
        err.map_err(LaunchError::Wait)?;
        Ok(Collected {
            code: code?,
            stdout,
            stderr,
        })
    }
}
