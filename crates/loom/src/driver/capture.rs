//! The capture of a run, after its worker stopped (decision 0058, spec §10.2 and §10.3).
//!
//! Once the worker's container has stopped, Loom never runs git in its clone or reads a file from
//! it. [`Capturing::take`] makes the run reach Loom as data, in this order:
//!
//! 1. the capturer runs `loom kit capture` in a sandbox (a container in production) and Loom reads
//!    the capture folder `<data_dir>/captures/<run id>/` as an untrusted file;
//! 2. the repository's inspection repository fetches the P03 mirror, so the bundle's prerequisite
//!    (the base) is there;
//! 3. the bundle is fetched into it, with fsck, and checked against the manifest.
//!
//! What this leaves is a [`Captured`]: the run's refs in the inspection repository and the
//! capture folder, which the verdict and the finish step read and which `Driver::discard` removes
//! together with the run's refs.
//!
//! **Whose failure is it.** A capture that times out, makes `loom kit capture` fail, leaves an
//! invalid folder, or brings a bundle Loom refuses is the worker's doing (it can only break its own
//! clone): [`Failure::Worker`], which fails the run with `capture: <what>` and uses its retry
//! (R-e, R-y). Everything else is Loom's or the host's (a bad request, Podman, rootless missing,
//! the disk, git, the inspection repository): [`Failure::Loom`], which the driver turns into an
//! interrupted run that uses no retry, and an error for the step.

use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;

use loom_core::decider::BoxFuture;
use loom_core::run::RunId;
use loom_gate::repo::RepoId;
use loom_run::WorkerClone;
use loom_run::capture::{Capture, CaptureError, CaptureSpec, Capturer};
use loom_run::dispatch;
use loom_run::workspace::mirror_path;

use super::{DriverError, RunPlan};
use crate::config::CaptureConfig;
use crate::inspect::{InspectError, InspectRepo, RunRefs};
use crate::step::Remote;

/// The folder under the data directory that holds the capture folders.
pub const CAPTURES: &str = "captures";

/// [`Capturer`] as a trait object, so that the driver's type does not name the capturer
/// (`PodmanCapturer` in production, `LocalCapturer` in tests).
pub trait RunCapturer: Send + Sync {
    /// Captures `spec.work` into `spec.out`, as [`Capturer::capture`].
    fn capture<'a>(
        &'a self,
        spec: &'a CaptureSpec<'a>,
    ) -> BoxFuture<'a, Result<Capture, CaptureError>>;
}

impl<C: Capturer> RunCapturer for C {
    fn capture<'a>(
        &'a self,
        spec: &'a CaptureSpec<'a>,
    ) -> BoxFuture<'a, Result<Capture, CaptureError>> {
        Box::pin(Capturer::capture(self, spec))
    }
}

/// How the driver captures a run and reads what it brought.
#[derive(Clone)]
pub struct Capturing {
    capturer: Arc<dyn RunCapturer>,
    config: CaptureConfig,
    remote: Remote,
}

impl Capturing {
    /// Captures with `capturer`, under the server's `[capture]` section. `remote` is how Loom asks
    /// the component repositories for a branch's tip (the implementer's "pushed").
    #[must_use]
    pub fn new(capturer: Arc<dyn RunCapturer>, config: CaptureConfig, remote: Remote) -> Self {
        Self {
            capturer,
            config,
            remote,
        }
    }

    /// The server's `[capture]` section.
    pub(super) fn config(&self) -> &CaptureConfig {
        &self.config
    }

    /// How Loom asks the component repositories for a tip.
    pub(super) fn remote(&self) -> &Remote {
        &self.remote
    }

    /// Captures the clone `worker` of the run `run` of `plan`, whose base commit is `base`, and
    /// fetches the capture into the repository's inspection repository. On a failure nothing is
    /// left: the capture folder is removed (the bundle's own refs are removed by the fetch).
    pub(super) async fn take(
        &self,
        data_dir: &Path,
        run: RunId,
        plan: &RunPlan,
        worker: &WorkerClone,
        base: &str,
    ) -> Result<Captured, Failure> {
        let out = data_dir.join(CAPTURES).join(run.to_string());
        let taken = self.fetch(data_dir, run, plan, worker, base, &out).await;
        if taken.is_err() {
            remove_folder(&out);
        }
        taken
    }

    async fn fetch(
        &self,
        data_dir: &Path,
        run: RunId,
        plan: &RunPlan,
        worker: &WorkerClone,
        base: &str,
        out: &Path,
    ) -> Result<Captured, Failure> {
        let limits = self.config.limits;
        let spec = CaptureSpec {
            run,
            work: worker,
            out: out.to_owned(),
            base: base.to_owned(),
            branch: plan.branch.clone(),
            limits,
        };
        let capture = self.capturer.capture(&spec).await.map_err(of_capture)?;
        let repo = RepoId::from_str(&plan.repo_slug)
            .map_err(|e| Failure::Loom(DriverError::Capture(e.to_string())))?;
        let repo = InspectRepo::open(data_dir, &repo)
            .await
            .map_err(of_inspect)?
            .with_limits(limits);
        repo.refresh_from_mirror(&mirror_path(data_dir, &plan.repo_url))
            .await
            .map_err(of_inspect)?;
        let refs = repo.fetch_bundle(&capture).await.map_err(of_inspect)?;
        Ok(Captured {
            repo,
            refs,
            capture,
            max_log_bytes: limits.max_log_bytes,
        })
    }
}

/// Removes a capture folder; one that is not there is fine.
pub(super) fn remove_folder(dir: &Path) {
    if let Err(e) = std::fs::remove_dir_all(dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(dir = %dir.display(), "cannot remove the capture folder: {e}");
    }
}

/// A run's capture, fetched into the inspection repository.
#[derive(Debug, Clone)]
pub struct Captured {
    repo: InspectRepo,
    refs: RunRefs,
    capture: Capture,
    max_log_bytes: u64,
}

impl Captured {
    /// The inspection repository that holds the run's refs.
    #[must_use]
    pub fn repo(&self) -> &InspectRepo {
        &self.repo
    }

    /// The run's two commits in it, checked against the manifest.
    #[must_use]
    pub fn refs(&self) -> &RunRefs {
        &self.refs
    }

    /// The capture folder and its manifest.
    #[must_use]
    pub fn capture(&self) -> &Capture {
        &self.capture
    }

    /// The subagent starts of the run, from the capture's copy of the dispatch log.
    ///
    /// # Errors
    /// What is wrong with the log, as text: not a regular file, over its cap, a bad line.
    pub fn dispatches(&self) -> Result<Vec<dispatch::Entry>, String> {
        let lines = self
            .capture
            .log::<serde_json::Value>("dispatches.jsonl", self.max_log_bytes)
            .map_err(|e| e.to_string())?;
        dispatch::entries(lines).map_err(|e| e.to_string())
    }
}

/// Why a run has no capture.
#[derive(Debug)]
pub(super) enum Failure {
    /// The worker's doing; the text is what the run's verdict says, `capture: <what>`.
    Worker(String),
    /// Loom's or the host's.
    Loom(DriverError),
}

/// The worker's capture failures are those it can cause by what it leaves in its own clone.
fn of_capture(error: CaptureError) -> Failure {
    match error {
        CaptureError::Timeout(_) | CaptureError::Failed { .. } | CaptureError::Invalid(_) => {
            Failure::Worker(format!("capture: {error}"))
        }
        other => Failure::Loom(DriverError::Capture(other.to_string())),
    }
}

/// A bundle Loom refuses is the worker's; every other error is of Loom's own repository.
fn of_inspect(error: InspectError) -> Failure {
    match error {
        InspectError::Bundle(_) => Failure::Worker(format!("capture: {error}")),
        other => Failure::Loom(DriverError::Capture(other.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn what_the_worker_can_break_fails_its_run_and_the_rest_is_looms() {
        let worker = [
            CaptureError::Timeout(Duration::from_secs(1)),
            CaptureError::Failed {
                code: Some(1),
                stderr: "no".into(),
            },
            CaptureError::Invalid("a link".into()),
        ];
        for error in worker {
            let text = error.to_string();
            assert!(
                matches!(of_capture(error), Failure::Worker(w) if w == format!("capture: {text}"))
            );
        }
        for error in [
            CaptureError::Spec("x".into()),
            CaptureError::NotRootless,
            CaptureError::WorkerRunning(RunId::new()),
        ] {
            assert!(matches!(of_capture(error), Failure::Loom(_)));
        }
        assert!(matches!(
            of_inspect(InspectError::Bundle("bad".into())),
            Failure::Worker(w) if w == "capture: the bundle is refused: bad"
        ));
        assert!(matches!(
            of_inspect(InspectError::Config("c".into())),
            Failure::Loom(_)
        ));
    }
}
