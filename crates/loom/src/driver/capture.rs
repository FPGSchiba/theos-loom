//! The capture of a run, after its worker stopped (decision 0058, spec §10.2, §10.3 and §11.4).
//!
//! Once the worker's container has stopped, Loom never runs git in its clone or reads a file from
//! it. [`Capturing::take`] makes the run reach Loom as data, in this order:
//!
//! 1. the run's base commit, pinned in the repository's inspection repository before the worker
//!    started, is fetched from GitHub when the pin is gone;
//! 2. the capturer runs `loom kit capture` in a sandbox (a container in production) and Loom reads
//!    the capture folder `<data_dir>/captures/<run id>/` as an untrusted file;
//! 3. the bundle is fetched into the inspection repository, with fsck, and checked against the
//!    manifest.
//!
//! What this leaves is a [`Captured`]: the run's refs in the inspection repository and the
//! capture folder, which the verdict and the finish step read. [`Capturing::reopen`] gives it again
//! from those two, in any process; `Driver::discard` removes both.
//!
//! **Only the worker's clone fails a run** (spec §11.4): `loom kit capture` failed or ran out of time
//! in its started container, the folder is invalid, or the bundle is refused
//! ([`Failure::Worker`]). Anything else is a fault of Loom's at a known place ([`Failure::Loom`]), and
//! the capture is tried again.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use loom_core::decider::BoxFuture;
use loom_core::fault::{Fault, Place};
use loom_core::run::RunId;
use loom_run::WorkerClone;
use loom_run::capture::{BUNDLE, CAPTURES, Capture, CaptureError, CaptureSpec, Capturer, read};
use loom_run::dispatch;
use loom_store::runs::RunRow;
use serde_json::{Value, json};

use super::{faults, inspection};
use crate::backoff::Backoff;
use crate::config::CaptureConfig;
use crate::digest::sha256_hex_of;
use crate::inspect::{InspectError, InspectRepo, RunRefs, base_ref, start_ref};
use crate::step::Remote;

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
    backoff: Backoff,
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
            backoff: Backoff::default(),
        }
    }

    /// Waits as `backoff` says between tries of what a verdict asks GitHub.
    #[must_use]
    pub fn with_backoff(mut self, backoff: Backoff) -> Self {
        self.backoff = backoff;
        self
    }

    /// How the reads of GitHub that a verdict needs are tried again.
    pub(super) fn backoff(&self) -> &Backoff {
        &self.backoff
    }

    /// The server's `[capture]` section.
    pub(super) fn config(&self) -> &CaptureConfig {
        &self.config
    }

    /// Fetches the default branch as GitHub has it now into the run's inspection repository: a worker
    /// may have merged a newer one than it started from.
    pub(super) async fn fetch_base(&self, captured: &Captured, row: &RunRow) -> Result<(), Fault> {
        let (from, reference) = (&row.inputs.repo, base_ref(row.id));
        self.backoff
            .read("the default branch", || {
                self.remote
                    .fetch_as(captured.repo(), &from.url, &from.default_branch, &reference)
            })
            .await
            .map_err(|e| faults::remote(&e, &from.slug))
    }

    /// The tip of the run's branch, asked of the remote itself (R-z).
    pub(super) async fn tip(&self, row: &RunRow) -> Result<Option<String>, Fault> {
        let from = &row.inputs.repo;
        self.backoff
            .read("the tip of the run's branch", || {
                self.remote.tip(&from.url, &row.branch)
            })
            .await
            .map_err(|e| faults::remote(&e, &from.slug))
    }

    /// Captures `worker`, the clone of the run `row`, and fetches the capture into the
    /// repository's inspection repository. What an earlier capture of the run left goes first.
    /// `remote` is where the run's repository is fetched from; `stopped` says whether everything that
    /// could write into the capture folder has ended. Also returns the digest of the accepted bundle.
    pub(super) async fn take(
        &self,
        data_dir: &Path,
        row: &RunRow,
        worker: &WorkerClone,
        remote: &Remote,
        stopped: bool,
    ) -> Result<(Captured, String), Failure> {
        let out = folder(data_dir, row.id);
        match loom_run::remove_run_tree(&out, stopped).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                let what = format!("cannot remove what an earlier capture left: {e}");
                return Err(Failure::loom(Fault::new(Place::Host, what)));
            }
        }
        let slug = &row.inputs.repo.slug;
        let of_inspect = |e: InspectError| of_inspect(&e, slug);
        let repo = self.repository(data_dir, slug).await.map_err(of_inspect)?;
        repo.drop_capture(row.id).await.map_err(of_inspect)?;
        ensure_base(&repo, row, remote)
            .await
            .map_err(Failure::loom)?;
        let spec = CaptureSpec {
            run: row.id,
            work: worker,
            out,
            base: row.base_commit.clone(),
            branch: row.branch.clone(),
            limits: self.config.limits,
        };
        let capture = self
            .capturer
            .capture(&spec)
            .await
            .map_err(|e| of_capture(&e))?;
        let refs = repo.fetch_bundle(&capture).await.map_err(of_inspect)?;
        let bundle_sha256 = bundle_digest(&capture).await.map_err(|e| of_capture(&e))?;
        Ok((self.captured(repo, refs, capture), bundle_sha256))
    }

    /// The capture of `row` as [`Capturing::take`] left it, opened again from its folder and its refs.
    /// When the inspection repository was made again since, the bundle is fetched into it once more.
    /// `None` when the folder is gone or damaged, which only the folder itself proves: it does not read,
    /// or its bundle is not the accepted one any more (by the digest in the record). A git that refuses
    /// the accepted bundle now is the repository's fault, and the capture stays.
    pub(super) async fn reopen(
        &self,
        data_dir: &Path,
        row: &RunRow,
        remote: &Remote,
    ) -> Result<Option<Captured>, Fault> {
        let out = folder(data_dir, row.id);
        let capture = match read(&out, row.id, &row.base_commit, &self.config.limits) {
            Ok(capture) => capture,
            Err(CaptureError::Io { source, .. })
                if source.kind() == std::io::ErrorKind::NotFound =>
            {
                return Ok(None);
            }
            Err(error) => {
                return match of_capture(&error) {
                    Failure::Loom { fault, .. } => Err(fault),
                    Failure::Worker(why) => Ok(damaged(row.id, &why)),
                };
            }
        };
        let slug = &row.inputs.repo.slug;
        let of = |e: InspectError| faults::inspect(&e, slug);
        let repo = self.repository(data_dir, slug).await.map_err(of)?;
        if let Some(refs) = repo.refs_of(&capture.manifest).await.map_err(of)? {
            return Ok(Some(self.captured(repo, refs, capture)));
        }
        match bundle_digest(&capture).await {
            Ok(now) if row.bundle_sha256.as_ref().is_some_and(|then| *then != now) => {
                return Ok(damaged(
                    row.id,
                    "its bundle is not the accepted one any more",
                ));
            }
            Ok(_) => {}
            Err(error) => {
                return match of_capture(&error) {
                    Failure::Loom { fault, .. } => Err(fault),
                    Failure::Worker(why) => Ok(damaged(row.id, &why)),
                };
            }
        }
        tracing::warn!(run = %row.id, "the run's refs are gone; its capture is fetched again");
        repo.drop_capture(row.id).await.map_err(of)?;
        ensure_base(&repo, row, remote).await?;
        match repo.fetch_bundle(&capture).await {
            Ok(refs) => Ok(Some(self.captured(repo, refs, capture))),
            Err(InspectError::Bundle(why)) => Ok(damaged(row.id, &why)),
            Err(other) => Err(of(other)),
        }
    }

    /// The inspection repository of the repository `slug`, under the server's caps.
    async fn repository(&self, data_dir: &Path, slug: &str) -> Result<InspectRepo, InspectError> {
        let repo = inspection(data_dir, slug).await?;
        Ok(repo.with_limits(self.config.limits))
    }

    fn captured(&self, repo: InspectRepo, refs: RunRefs, capture: Capture) -> Captured {
        Captured {
            repo,
            refs,
            capture,
            max_log_bytes: self.config.limits.max_log_bytes,
        }
    }
}

/// The capture folder of `run`.
pub(super) fn folder(data_dir: &Path, run: RunId) -> PathBuf {
    data_dir.join(CAPTURES).join(run.to_string())
}

/// The sha-256 of the bundle of `capture`, in lower-case hex.
async fn bundle_digest(capture: &Capture) -> Result<String, CaptureError> {
    let capture = capture.clone();
    let path = capture.dir.join(BUNDLE);
    let io = |source| CaptureError::Io {
        what: "read",
        path,
        source,
    };
    let read = tokio::task::spawn_blocking(move || {
        let file = capture
            .open(BUNDLE)?
            .ok_or_else(|| CaptureError::Invalid(format!("{BUNDLE} is missing")))?;
        Ok::<_, CaptureError>(sha256_hex_of(file))
    });
    match read.await {
        Ok(digest) => digest?.map_err(io),
        Err(e) => Err(io(std::io::Error::other(e))),
    }
}

/// A capture that was fine and is not any more: the disk lost it.
fn damaged(run: RunId, why: &str) -> Option<Captured> {
    tracing::error!(%run, "the run's capture is damaged: {why}");
    None
}

/// Fetches the run's base commit from `remote` unless it is still pinned in `repo`.
async fn ensure_base(repo: &InspectRepo, row: &RunRow, remote: &Remote) -> Result<(), Fault> {
    let from = &row.inputs.repo;
    let pinned = repo.has_start(row.id, &row.base_commit).await;
    if pinned.map_err(|e| faults::inspect(&e, &from.slug))? {
        return Ok(());
    }
    tracing::warn!(run = %row.id, "the run's base commit is not pinned any more; it is fetched");
    remote
        .fetch_commit(repo, &from.url, &row.base_commit, &start_ref(row.id))
        .await
        .map_err(|e| faults::remote(&e, &from.slug))
}

/// Removes a folder a worker could write to (`what` names it in the log); one that is not there is
/// fine. Directories the worker closed are opened up only when everything that could write there has
/// `stopped`.
pub(super) async fn remove_folder(dir: &Path, stopped: bool, what: &str) {
    if let Err(e) = loom_run::remove_run_tree(dir, stopped).await
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(dir = %dir.display(), "cannot remove the {what}: {e}");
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
        self.entries().map_err(|e| e.to_string())
    }

    fn entries(&self) -> Result<Vec<dispatch::Entry>, CaptureError> {
        let lines = self
            .capture
            .log::<Value>("dispatches.jsonl", self.max_log_bytes)?;
        dispatch::entries(lines).map_err(|e| CaptureError::Invalid(e.to_string()))
    }

    /// The subagent starts as they are stored with the run (a JSON array). A log that does not read is
    /// the worker's: it has none, and the verdict says what is wrong with it.
    pub(super) fn build_log(&self) -> Result<Value, Fault> {
        match self.entries() {
            Ok(entries) => serde_json::to_value(entries)
                .map_err(|e| Fault::new(Place::Host, format!("the dispatch log: {e}"))),
            Err(error) => match of_capture(&error) {
                Failure::Worker(why) => {
                    tracing::warn!("the run's dispatch log is not kept: {why}");
                    Ok(json!([]))
                }
                Failure::Loom { fault, .. } => Err(fault),
            },
        }
    }
}

/// Why a run has no capture.
#[derive(Debug)]
pub(super) enum Failure {
    /// The worker's clone caused it: what the run's verdict says, `capture: <what>`.
    Worker(String),
    /// A fault of Loom's; nothing is known of the clone.
    Loom {
        fault: Fault,
        /// A container of the run may still run, and write into its folders.
        may_run: bool,
    },
}

impl Failure {
    fn loom(fault: Fault) -> Self {
        Self::Loom {
            fault,
            may_run: false,
        }
    }
}

/// The worker's capture failures are those it can cause by what it leaves in its own clone; every
/// other is the host's.
fn of_capture(error: &CaptureError) -> Failure {
    let what = format!("capture: {error}");
    let may_run = match error {
        CaptureError::Timeout(_) | CaptureError::Failed { .. } | CaptureError::Invalid(_) => {
            return Failure::Worker(what);
        }
        CaptureError::Spec(_) | CaptureError::NotRootless | CaptureError::Io { .. } => false,
        CaptureError::WorkerRunning(_) => true,
        #[cfg(target_os = "linux")]
        CaptureError::Start(_) => false,
        #[cfg(target_os = "linux")]
        CaptureError::Podman(_) => true,
    };
    Failure::Loom {
        fault: Fault::new(Place::Host, what),
        may_run,
    }
}

/// A bundle Loom refuses is the worker's; every other error is of Loom's own repository of `repo`.
fn of_inspect(error: &InspectError, repo: &str) -> Failure {
    match error {
        InspectError::Bundle(_) | InspectError::Rejected(_) => {
            Failure::Worker(format!("capture: {error}"))
        }
        InspectError::Git(_)
        | InspectError::Auth(_)
        | InspectError::Io { .. }
        | InspectError::Config(_)
        | InspectError::Refused(_)
        | InspectError::Name(_)
        | InspectError::HostGit { .. }
        | InspectError::OutOfTime(_) => Failure::loom(faults::inspect(error, repo)),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    // AC: TU-05.4
    #[test]
    fn only_what_the_worker_s_clone_caused_fails_the_run() {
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
            let got = of_capture(&error);
            assert!(
                matches!(&got, Failure::Worker(what) if *what == format!("capture: {text}")),
                "{got:?}"
            );
        }
        for refused in [
            InspectError::Bundle("bad".into()),
            InspectError::Rejected("bad".into()),
        ] {
            let refused = of_inspect(&refused, "o/n");
            assert!(
                matches!(&refused, Failure::Worker(what) if what == "capture: the bundle is refused: bad"),
                "{refused:?}"
            );
        }
    }

    // AC: TU-05.4
    #[test]
    fn every_other_failure_is_loom_s_at_its_place() {
        let disk = CaptureError::Io {
            what: "create",
            path: "p".into(),
            source: std::io::Error::other("disk"),
        };
        for (error, running) in [
            (CaptureError::Spec("x".into()), false),
            (CaptureError::NotRootless, false),
            (disk, false),
            (CaptureError::WorkerRunning(RunId::new()), true),
        ] {
            let text = error.to_string();
            let got = of_capture(&error);
            assert!(
                matches!(&got, Failure::Loom { fault, may_run }
                    if fault.place == Place::Host && fault.what.contains(&text) && *may_run == running),
                "{got:?}"
            );
        }
        let broken = of_inspect(&InspectError::Config("c".into()), "o/n");
        let repository = Place::Repository { repo: "o/n".into() };
        assert!(
            matches!(&broken, Failure::Loom { fault, may_run: false } if fault.place == repository),
            "{broken:?}"
        );
    }

    // A container that never started is gone; one that Podman could not remove may run.
    // AC: TU-05.4
    #[cfg(target_os = "linux")]
    #[test]
    fn podman_s_failures_are_the_host_s_and_say_whether_the_container_may_run() {
        use loom_run::podman::PodmanError;
        let error = || PodmanError::TimedOut {
            what: "podman".to_owned(),
        };
        for (got, running) in [
            (of_capture(&CaptureError::Start(error())), false),
            (of_capture(&CaptureError::Podman(error())), true),
        ] {
            assert!(
                matches!(&got, Failure::Loom { fault, may_run }
                    if fault.place == Place::Host && *may_run == running),
                "{got:?}"
            );
        }
    }
}
