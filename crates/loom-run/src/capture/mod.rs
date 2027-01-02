//! What a run leaves behind as data (decision 0058, spec §10.2): the capture a sandbox makes of
//! the worker's clone, and the manifest that describes it.
//!
//! A [`Capturer`] runs `loom kit capture` on a run's [`WorkerClone`] once its worker stopped:
//! `PodmanCapturer` in a locked-down container (production, Linux), [`LocalCapturer`] as a local
//! process (the fake loop, like P03's `LocalLauncher`). Either way the result is a capture folder
//! that Loom reads as untrusted ([`read`]): no link is followed (H3), its total size is checked
//! before anything is read (H5), and `capture.json` must be there and agree with the run.
//!
//! What this module does not check: that the shas `capture.json` names are the ones the bundle
//! holds. That is the inspection repository's job when it fetches the bundle (`loom::inspect`,
//! task C3); until then a [`Capture`] is only well-formed, not verified.

mod folder;
mod limits;
mod local;
pub mod manifest;
#[cfg(target_os = "linux")]
mod podman;
mod read;

use std::fs::File;
use std::future::Future;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use loom_core::run::RunId;
use serde::de::DeserializeOwned;
use thiserror::Error;

use crate::jsonl;
use crate::worker_clone::WorkerClone;

pub use limits::CaptureLimits;
pub use local::LocalCapturer;
pub use manifest::Manifest;
#[cfg(target_os = "linux")]
pub use podman::PodmanCapturer;
pub use read::read;

/// The folder under the data directory that holds the capture folders, one per run.
pub const CAPTURES: &str = "captures";
/// The logs under the clone's `.git/loom/` that a capture copies to `logs/`.
pub const LOGS: [&str; 3] = ["dispatches.jsonl", "skills.jsonl", "ask-decider.jsonl"];
/// The manifest's file name in the capture folder.
pub const MANIFEST: &str = "capture.json";
/// The bundle's file name in the capture folder.
pub const BUNDLE: &str = "run.bundle";
/// The folder of the logs' copies in the capture folder.
pub const LOG_DIR: &str = "logs";

/// A capture did not happen, or what it left can't be used. Whose fault that is follows from the
/// variant (spec P05 §11.4): the worker's clone caused [`CaptureError::Timeout`],
/// [`CaptureError::Failed`] and [`CaptureError::Invalid`]; every other one is Loom's.
#[derive(Debug, Error)]
pub enum CaptureError {
    /// What was asked for can't be captured (a base that is not a sha, a branch git would read
    /// as an option).
    #[error("invalid request: {0}")]
    Spec(String),
    /// The capture did not end within its time, counted from its container's start; it was killed and
    /// removed.
    #[error("did not end within {0:?}")]
    Timeout(Duration),
    /// Something of the worker's container still runs; the capture never starts beside it (H8).
    #[error("the worker's container of run {0} still runs")]
    WorkerRunning(RunId),
    /// Podman does not run rootless; a capture never starts as root.
    #[error("podman does not run rootless")]
    NotRootless,
    /// `loom kit capture` exited with an error.
    #[error("loom kit capture failed ({code:?}): {stderr}")]
    Failed {
        /// Its exit code, when it had one.
        code: Option<i32>,
        /// The start of what it wrote to stderr.
        stderr: String,
    },
    /// The capture folder is missing a file, holds a link where a file belongs, is closed or too big,
    /// or `capture.json` does not agree with the run; or the clone's own folder is closed.
    #[error("invalid capture: {0}")]
    Invalid(String),
    /// A file operation of Loom's own failed.
    #[error("{what} {}: {source}", path.display())]
    Io {
        /// What was being done.
        what: &'static str,
        /// The path involved.
        path: PathBuf,
        /// The operating system's error.
        #[source]
        source: io::Error,
    },
    /// The capture's container never started: no image, or a Podman that cannot make it. The
    /// worker's clone was not looked at.
    #[cfg(target_os = "linux")]
    #[error("the capture's container did not start: {}", .0.said())]
    Start(#[source] crate::podman::PodmanError),
    /// A Podman call failed. The capture's container may still be there, and run.
    #[cfg(target_os = "linux")]
    #[error(transparent)]
    Podman(#[from] crate::podman::PodmanError),
}

/// What to capture: one run's clone, into a fresh capture folder.
#[derive(Debug, Clone)]
pub struct CaptureSpec<'a> {
    /// The run.
    pub run: RunId,
    /// The run's clone, its worker stopped.
    pub work: &'a WorkerClone,
    /// The capture folder, `<data_dir>/captures/<run id>/`; it must not exist yet.
    pub out: PathBuf,
    /// The base commit: the bundle's prerequisite.
    pub base: String,
    /// The story branch `HEAD` must be on.
    pub branch: String,
    /// The caps.
    pub limits: CaptureLimits,
}

/// A capture folder whose manifest was read and agrees with the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capture {
    /// The capture folder.
    pub dir: PathBuf,
    /// Its `capture.json`.
    pub manifest: Manifest,
}

impl Capture {
    /// Opens `rel` (a path inside the capture folder, such as `run.bundle`) without following
    /// any link (H3): `None` when it does not exist.
    ///
    /// # Errors
    /// [`CaptureError::Invalid`] when a part of the path is a link, or it is not a regular file;
    /// [`CaptureError::Io`] when it can't be opened.
    pub fn open(&self, rel: &str) -> Result<Option<File>, CaptureError> {
        folder::open_in(&self.dir, rel).map_err(|source| file_error(&self.dir, rel, source))
    }

    /// The bytes of the log `name` (one of [`LOGS`]), at most `cap` of them; a missing log is
    /// empty.
    ///
    /// # Errors
    /// As [`Capture::open`], and [`CaptureError::Invalid`] when the log is longer than `cap`.
    pub fn log_bytes(&self, name: &str, cap: u64) -> Result<Vec<u8>, CaptureError> {
        let rel = format!("{LOG_DIR}/{name}");
        let Some(file) = self.open(&rel)? else {
            return Ok(Vec::new());
        };
        read_capped(file, cap, &rel)
            .map_err(|source| file_error(&self.dir, &rel, source))?
            .ok_or_else(|| CaptureError::Invalid(format!("{rel} is longer than {cap} bytes")))
    }

    /// The lines of the log `name` (one of [`LOGS`]), each a `T`; a missing log is empty.
    ///
    /// # Errors
    /// As [`Capture::log_bytes`] with `cap`, and [`CaptureError::Invalid`] for a line that is not
    /// a `T`.
    pub fn log<T: DeserializeOwned>(&self, name: &str, cap: u64) -> Result<Vec<T>, CaptureError> {
        let bytes = self.log_bytes(name, cap)?;
        jsonl::parse(&bytes).map_err(|e| CaptureError::Invalid(format!("{LOG_DIR}/{name}: {e}")))
    }
}

/// Captures a run's clone.
pub trait Capturer: Send + Sync {
    /// Runs `loom kit capture` on `spec.work` into `spec.out` and reads the result ([`read`]).
    fn capture(
        &self,
        spec: &CaptureSpec<'_>,
    ) -> impl Future<Output = Result<Capture, CaptureError>> + Send;
}

/// The arguments of `loom kit capture` for `spec`, with the capture folder at `out` as the
/// command sees it (`/out` in a container).
fn command_args(spec: &CaptureSpec<'_>, out: &str) -> Vec<String> {
    [
        "kit",
        "capture",
        "--out",
        out,
        "--base",
        &spec.base,
        "--branch",
        &spec.branch,
        "--run",
        &spec.run.to_string(),
        "--max-log-bytes",
        &spec.limits.max_log_bytes.to_string(),
    ]
    .map(str::to_owned)
    .to_vec()
}

/// Refuses a base that is not a full sha and a branch git or the command would read as an
/// option.
fn check_spec(spec: &CaptureSpec<'_>) -> Result<(), CaptureError> {
    if !manifest::is_sha(&spec.base) {
        return Err(CaptureError::Spec(format!(
            "the base {:?} is not a sha",
            spec.base
        )));
    }
    if spec.branch.is_empty() || spec.branch.starts_with('-') {
        return Err(CaptureError::Spec(format!(
            "the branch {:?} is not a branch name",
            spec.branch
        )));
    }
    Ok(())
}

/// Refuses a clone whose own folder its worker closed: no process could enter it, so a container
/// with it as its working directory would not start, as if the host were broken.
fn check_work(work: &WorkerClone) -> Result<std::fs::Metadata, CaptureError> {
    let path = work.mount_source();
    let meta = std::fs::metadata(path).map_err(|source| CaptureError::Io {
        what: "read",
        path: path.to_owned(),
        source,
    })?;
    #[cfg(unix)]
    if std::os::unix::fs::PermissionsExt::mode(&meta.permissions()) & 0o700 != 0o700 {
        return Err(CaptureError::Invalid(
            "the worker closed the folder of its clone to its owner".to_owned(),
        ));
    }
    Ok(meta)
}

/// Makes the capture folder: its parent as needed, the folder itself fresh and empty.
fn make_out(out: &Path) -> Result<(), CaptureError> {
    let io = |what, path: &Path| {
        let path = path.to_owned();
        move |source| CaptureError::Io { what, path, source }
    };
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(io("create", parent))?;
    }
    std::fs::create_dir(out).map_err(io("create", out))
}

/// The start of a command's stderr, for an error message.
fn stderr_head(bytes: &[u8]) -> String {
    const MAX: usize = 2000;
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim();
    match text.char_indices().nth(MAX) {
        Some((cut, _)) => format!("{}…", &text[..cut]),
        None => text.to_owned(),
    }
}

/// The bytes of `file`, `None` when it holds more than `cap`.
fn read_capped(file: File, cap: u64, rel: &str) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    file.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > cap {
        tracing::warn!(file = rel, cap, "a capture file is over its cap");
        return Ok(None);
    }
    Ok(Some(bytes))
}

/// A file error of the capture folder: links, odd file types and a folder or file that its owner may
/// not read are the capture's fault (Loom made the folder itself, open).
fn file_error(dir: &Path, rel: &str, source: io::Error) -> CaptureError {
    if matches!(
        source.kind(),
        io::ErrorKind::InvalidData | io::ErrorKind::PermissionDenied
    ) {
        CaptureError::Invalid(format!("{rel}: {source}"))
    } else {
        CaptureError::Io {
            what: "read",
            path: dir.join(rel),
            source,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(work: &WorkerClone) -> CaptureSpec<'_> {
        CaptureSpec {
            run: RunId::new(),
            work,
            out: PathBuf::from("/data/captures/r"),
            base: "a".repeat(40),
            branch: "story/ED-12".to_owned(),
            limits: CaptureLimits::default(),
        }
    }

    #[test]
    fn the_command_names_out_base_branch_run_and_the_log_cap() {
        let work = WorkerClone::at("/data/runs/r/work");
        let spec = spec(&work);
        let args = command_args(&spec, "/out").join(" ");
        assert_eq!(
            args,
            format!(
                "kit capture --out /out --base {} --branch story/ED-12 --run {} \
                 --max-log-bytes 16777216",
                "a".repeat(40),
                spec.run
            )
        );
    }

    #[test]
    fn a_base_that_is_no_sha_and_an_option_like_branch_are_refused() {
        let work = WorkerClone::at("/w");
        assert!(check_spec(&spec(&work)).is_ok());
        for base in ["HEAD", "--upload-pack=x", &"g".repeat(40), ""] {
            let mut bad = spec(&work);
            bad.base = base.to_owned();
            assert!(
                matches!(check_spec(&bad), Err(CaptureError::Spec(_))),
                "{base}"
            );
        }
        for branch in ["", "-x", "--exec=y"] {
            let mut bad = spec(&work);
            bad.branch = branch.to_owned();
            assert!(
                matches!(check_spec(&bad), Err(CaptureError::Spec(_))),
                "{branch}"
            );
        }
    }

    #[test]
    fn the_capture_folder_must_be_new() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let out = tmp.path().join("captures/r");
        make_out(&out).expect("a fresh folder");
        assert!(out.is_dir());
        assert!(matches!(make_out(&out), Err(CaptureError::Io { .. })));
    }

    // A folder that its owner may not enter is how the capture left it.
    // AC: TU-05.4
    #[test]
    fn what_the_capture_closed_is_the_capture_s_and_a_broken_disk_is_not() {
        use std::io::ErrorKind::{InvalidData, Other, PermissionDenied};
        let of = |kind: io::ErrorKind| file_error(Path::new("/c"), "logs", kind.into());
        for kind in [InvalidData, PermissionDenied] {
            assert!(matches!(of(kind), CaptureError::Invalid(_)), "{kind}");
        }
        assert!(matches!(of(Other), CaptureError::Io { .. }));
    }

    // Else every capture of such a clone would fail before it starts, as if the host were broken.
    // AC: TU-05.4
    #[cfg(unix)]
    #[test]
    fn a_clone_that_its_worker_closed_is_invalid() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        let work = tmp.path().join("work");
        std::fs::create_dir(&work).expect("work");
        let clone = WorkerClone::at(&work);
        assert!(check_work(&clone).is_ok());
        for mode in [0o000, 0o600, 0o500] {
            std::fs::set_permissions(&work, std::fs::Permissions::from_mode(mode)).expect("chmod");
            let closed = check_work(&clone);
            assert!(matches!(closed, Err(CaptureError::Invalid(_))), "{mode:o}");
        }
        std::fs::set_permissions(&work, std::fs::Permissions::from_mode(0o700)).expect("chmod");
    }

    #[test]
    fn a_long_stderr_is_cut() {
        assert_eq!(stderr_head(b"  loom: capture: no\n"), "loom: capture: no");
        let long = "x".repeat(3000);
        assert_eq!(stderr_head(long.as_bytes()).chars().count(), 2001);
    }
}
