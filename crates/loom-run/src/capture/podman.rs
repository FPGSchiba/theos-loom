//! The Podman capturer (spec §10.2, H8): `loom kit capture` in a rootless container that has no
//! network, no environment, no capability, a read-only root and caps on processes, memory, open
//! files and file size. Its only mounts are the run's clone at `/work` and the fresh capture
//! folder at `/out`, both `nosuid,nodev,noexec`. It is labelled `loom.run=<run id>`, so the
//! service's sweep removes one a crash left, and it is removed when the capture ends, also on a
//! timeout. Linux only (D2).

use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;

use loom_core::run::RunId;
use tokio::time::Instant;

use super::{
    Capture, CaptureError, CaptureSpec, Capturer, check_spec, command_args, make_out, read,
    stderr_head,
};
use crate::podman::{Podman, PodmanError, within};

/// The label key on everything of a run (as the launcher's).
const RUN_LABEL: &str = "loom.run";
/// Where the clone is mounted, and the command's working directory.
const WORK_DIR: &str = "/work";
/// Where the capture folder is mounted.
const OUT_DIR: &str = "/out";
/// The most processes the capture may run: git and the programs of the worker's configuration.
const PIDS_LIMIT: &str = "256";
/// The most memory the capture may use: git packs the bundle in it.
const MEMORY: &str = "2g";
/// The most files the capture may hold open.
const NOFILE: &str = "1024";
/// How long removing the container may take after the capture.
const CLEANUP_LIMIT: Duration = Duration::from_secs(10);
/// The most of its output Podman keeps for a capture (conmon truncates the log file there):
/// what the worker's configuration prints can't fill the host's disk.
const LOG_MAX: &str = "1mb";
/// The lines of the container's stderr read for an error message.
const STDERR_LINES: usize = 50;
/// The bytes of them read at most.
const STDERR_BYTES: u64 = 16 * 1024;
/// How long past the capture's own timeout Podman kills the container by itself, should Loom
/// no longer be there to do it (a dropped capture).
const BACKSTOP: Duration = Duration::from_secs(10);

/// Runs `loom kit capture` in a locked-down container of `image` (the worker image in
/// production, `[capture] image`; spec R-ad).
#[derive(Debug, Clone)]
pub struct PodmanCapturer {
    podman: Podman,
    image: String,
    volumes: Vec<String>,
}

impl PodmanCapturer {
    /// A capturer with the Podman at `program` and the image `image`, whose `loom` is the
    /// server's own build.
    #[must_use]
    pub fn new(program: impl Into<String>, image: impl Into<String>) -> Self {
        Self {
            podman: Podman::new(program),
            image: image.into(),
            volumes: Vec::new(),
        }
    }

    /// Mounts one more volume, `<host>:<container>[:opts]`: for an image without `loom`, this
    /// build's binary, read-only (CI, R-ad). Never a per-run folder.
    #[must_use]
    pub fn with_volume(mut self, spec: impl Into<String>) -> Self {
        self.volumes.push(spec.into());
        self
    }

    /// Starts the container and waits for it, all within `deadline`.
    async fn run(
        &self,
        args: &[String],
        deadline: Instant,
        limit: Duration,
    ) -> Result<(), CaptureError> {
        let timed_out = |error: PodmanError| match error {
            PodmanError::TimedOut { .. } => CaptureError::Timeout(limit),
            other => CaptureError::Podman(other),
        };
        let id = within(deadline, "podman run", self.podman.run_detached(args))
            .await
            .map_err(timed_out)?;
        let code = within(deadline, "podman wait", self.podman.wait(&id))
            .await
            .map_err(timed_out)?;
        if code == 0 {
            return Ok(());
        }
        let stderr = self
            .podman
            .stderr_of(&id, STDERR_LINES, STDERR_BYTES)
            .await
            .unwrap_or_else(|error| {
                format!("(its output could not be read: {error})").into_bytes()
            });
        Err(CaptureError::Failed {
            code: Some(code),
            stderr: stderr_head(&stderr),
        })
    }
}

impl Capturer for PodmanCapturer {
    /// Refuses unless Podman runs rootless and nothing of the run's worker still runs; makes the
    /// capture folder, runs the container within `spec.limits.timeout`, removes it (killing it
    /// on a timeout), then reads the folder.
    async fn capture(&self, spec: &CaptureSpec<'_>) -> Result<Capture, CaptureError> {
        check_spec(spec)?;
        if !self.podman.is_rootless().await? {
            return Err(CaptureError::NotRootless);
        }
        let label = format!("{RUN_LABEL}={}", spec.run);
        if !self.podman.running_by_label(&label).await?.is_empty() {
            return Err(CaptureError::WorkerRunning(spec.run));
        }
        make_out(&spec.out)?;
        let work = spec.work.mount_source();
        let owner = std::fs::metadata(work).map_err(|source| CaptureError::Io {
            what: "read",
            path: work.to_owned(),
            source,
        })?;
        let args = run_args(&RunArgs {
            spec,
            label: &label,
            user: (owner.uid(), owner.gid()),
            image: &self.image,
            work,
            volumes: &self.volumes,
        });
        let limit = spec.limits.timeout;
        let mut removal = Removal {
            podman: self.podman.clone(),
            name: container_name(spec.run),
            done: false,
        };
        let ran = self.run(&args, Instant::now() + limit, limit).await;
        let removed = removal.remove().await;
        if let (Err(_), Err(cleanup)) = (&ran, &removed) {
            tracing::warn!(%cleanup, run = %spec.run, "could not remove a failed capture's container");
        }
        ran?;
        removed?;
        read(&spec.out, spec.run, &spec.base, &spec.limits)
    }
}

fn container_name(run: RunId) -> String {
    format!("loom-capture-{run}")
}

/// Removes the capture's container: when asked, or in the background when the capture is
/// dropped before it got there (a cancel), so none is left running.
struct Removal {
    podman: Podman,
    name: String,
    done: bool,
}

impl Removal {
    async fn remove(&mut self) -> Result<(), PodmanError> {
        self.done = true;
        within(
            Instant::now() + CLEANUP_LIMIT,
            "podman rm",
            self.podman.rm_force(std::slice::from_ref(&self.name)),
        )
        .await
    }
}

impl Drop for Removal {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let podman = self.podman.clone();
            let name = std::mem::take(&mut self.name);
            runtime.spawn(async move {
                let removed = within(
                    Instant::now() + CLEANUP_LIMIT,
                    "podman rm",
                    podman.rm_force(&[name]),
                )
                .await;
                if let Err(error) = removed {
                    tracing::warn!(%error, "could not remove a dropped capture's container");
                }
            });
        }
    }
}

/// What one `podman run` of a capture is made of.
struct RunArgs<'a> {
    spec: &'a CaptureSpec<'a>,
    label: &'a str,
    user: (u32, u32),
    image: &'a str,
    work: &'a Path,
    volumes: &'a [String],
}

/// The arguments after `podman run -d` (spec §10.2, H8).
fn run_args(a: &RunArgs<'_>) -> Vec<String> {
    let (uid, gid) = a.user;
    // A per-run folder: private SELinux label, no set-uid, devices or programs run from it.
    let per_run =
        |host: &Path, dir: &str| format!("{}:{dir}:rw,Z,nosuid,nodev,noexec", host.display());
    let fsize = a.spec.limits.max_bundle_bytes.to_string();
    let backstop = (a.spec.limits.timeout + BACKSTOP).as_secs().to_string();
    let mut args: Vec<String> = vec![
        "--name".into(),
        container_name(a.spec.run),
        "--label".into(),
        a.label.into(),
        "--userns=keep-id".into(),
        "--user".into(),
        format!("{uid}:{gid}"),
        "--network".into(),
        "none".into(),
        // Podman copies the host's proxy variables, and with `env_host` in containers.conf its
        // whole environment, into a container unless told not to.
        "--http-proxy=false".into(),
        "--env-host=false".into(),
        // A capped log: conmon truncates it at the size.
        "--log-driver".into(),
        "k8s-file".into(),
        "--log-opt".into(),
        format!("max-size={LOG_MAX}"),
        // Podman's own kill, past Loom's, for a capture Loom dropped.
        "--timeout".into(),
        backstop,
        "--read-only".into(),
        "--cap-drop=all".into(),
        "--security-opt".into(),
        "no-new-privileges".into(),
        "--pids-limit".into(),
        PIDS_LIMIT.into(),
        "--memory".into(),
        MEMORY.into(),
        "--ulimit".into(),
        format!("nofile={NOFILE}:{NOFILE}"),
        "--ulimit".into(),
        format!("fsize={fsize}:{fsize}"),
        "-v".into(),
        per_run(a.work, WORK_DIR),
        "-v".into(),
        per_run(&a.spec.out, OUT_DIR),
    ];
    for volume in a.volumes {
        args.extend(["-v".into(), volume.clone()]);
    }
    args.extend(["-w".into(), WORK_DIR.into(), a.image.into(), "loom".into()]);
    args.extend(command_args(a.spec, OUT_DIR));
    args
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::capture::CaptureLimits;
    use crate::worker_clone::WorkerClone;

    #[test]
    fn the_run_args_lock_the_capture_down() {
        let work = WorkerClone::at("/data/runs/r/work");
        let spec = CaptureSpec {
            run: RunId::new(),
            work: &work,
            out: PathBuf::from("/data/captures/r"),
            base: "a".repeat(40),
            branch: "story/ED-12".to_owned(),
            limits: CaptureLimits::default(),
        };
        let args = run_args(&RunArgs {
            spec: &spec,
            label: "loom.run=r",
            user: (1000, 1001),
            image: "img",
            work: work.mount_source(),
            volumes: &["/b/loom:/usr/local/bin/loom:ro".to_owned()],
        })
        .join(" ");
        let run = spec.run;
        assert_eq!(
            args,
            format!(
                "--name loom-capture-{run} --label loom.run=r --userns=keep-id --user 1000:1001 \
                 --network none --http-proxy=false --env-host=false --log-driver k8s-file \
                 --log-opt max-size=1mb --timeout 130 --read-only --cap-drop=all \
                 --security-opt no-new-privileges --pids-limit 256 --memory 2g \
                 --ulimit nofile=1024:1024 --ulimit fsize=1073741824:1073741824 \
                 -v /data/runs/r/work:/work:rw,Z,nosuid,nodev,noexec \
                 -v /data/captures/r:/out:rw,Z,nosuid,nodev,noexec \
                 -v /b/loom:/usr/local/bin/loom:ro -w /work img loom kit capture --out /out \
                 --base {} --branch story/ED-12 --run {run} --max-log-bytes 16777216",
                "a".repeat(40)
            )
        );
        let passes_env = args
            .split(' ')
            .any(|a| a == "--env" || a == "-e" || a.starts_with("--env=") || a == "--env-file");
        assert!(!passes_env, "no environment: {args}");
    }
}
