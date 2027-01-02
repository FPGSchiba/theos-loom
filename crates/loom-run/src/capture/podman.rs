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
    Capture, CaptureError, CaptureSpec, Capturer, check_spec, check_work, command_args, make_out,
    read, stderr_head,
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
/// How long Podman may take to start the container: Loom's own time, as the worker's begins once it
/// runs. Long enough for a busy host, and for an image that is pulled first.
const START_LIMIT: Duration = Duration::from_secs(120);
/// The lines of the container's stderr read for an error message.
const STDERR_LINES: usize = 50;
/// The bytes of them read at most.
const STDERR_BYTES: u64 = 16 * 1024;
/// How long past the capture's own timeout Podman kills the container by itself, should Loom
/// no longer be there to do it (a dropped capture). Podman counts from the container's start, so a
/// slow start takes nothing of it, and it never cuts the worker's time short.
const BACKSTOP: Duration = Duration::from_secs(10);

/// Runs `loom kit capture` in a locked-down container of `image` (the worker image in
/// production, `[capture] image`; spec R-ad).
#[derive(Debug, Clone)]
pub struct PodmanCapturer {
    podman: Podman,
    image: String,
    volumes: Vec<String>,
    /// [`START_LIMIT`], but in a test.
    start_limit: Duration,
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
            start_limit: START_LIMIT,
        }
    }

    /// Mounts one more volume, `<host>:<container>[:opts]`: for an image without `loom`, this
    /// build's binary, read-only (CI, R-ad). Never a per-run folder.
    #[must_use]
    pub fn with_volume(mut self, spec: impl Into<String>) -> Self {
        self.volumes.push(spec.into());
        self
    }

    /// Starts the container, within its own limit, and waits for it, `limit` from then on.
    async fn run(&self, args: &[String], limit: Duration) -> Result<(), CaptureError> {
        let timed_out = |error: PodmanError| match error {
            PodmanError::TimedOut { .. } => CaptureError::Timeout(limit),
            other => CaptureError::Podman(other),
        };
        // Also when it ran out of time: nobody knows then that the container ran.
        let start = Instant::now() + self.start_limit;
        let id = within(start, "podman run", self.podman.run_detached(args))
            .await
            .map_err(CaptureError::Start)?;
        let deadline = Instant::now() + limit;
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
    /// Refuses unless Podman runs rootless and nothing of the run's worker still runs; removes what
    /// an earlier capture of the run left, makes the capture folder, runs the container for at most
    /// `spec.limits.timeout` from its start, removes it (killing it on a timeout), then reads the folder.
    ///
    /// When the container cannot be removed that is the error, whatever the command in it said: it
    /// may still run and write into the folder.
    async fn capture(&self, spec: &CaptureSpec<'_>) -> Result<Capture, CaptureError> {
        check_spec(spec)?;
        if !self.podman.is_rootless().await? {
            return Err(CaptureError::NotRootless);
        }
        let label = format!("{RUN_LABEL}={}", spec.run);
        if !self.podman.running_by_label(&label).await?.is_empty() {
            return Err(CaptureError::WorkerRunning(spec.run));
        }
        let owner = check_work(spec.work)?;
        let name = container_name(spec.run);
        within(
            Instant::now() + CLEANUP_LIMIT,
            "podman rm",
            self.podman.rm_force(std::slice::from_ref(&name)),
        )
        .await?;
        make_out(&spec.out)?;
        let args = run_args(&RunArgs {
            spec,
            label: &label,
            user: (owner.uid(), owner.gid()),
            image: &self.image,
            work: spec.work.mount_source(),
            volumes: &self.volumes,
        });
        let mut removal = Removal {
            podman: self.podman.clone(),
            name,
            done: false,
        };
        let ran = self.run(&args, spec.limits.timeout).await;
        if let Err(cleanup) = removal.remove().await {
            if let Err(error) = ran {
                tracing::warn!(%error, run = %spec.run, "a capture failed whose container stays");
            }
            return Err(cleanup.into());
        }
        ran?;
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
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use super::*;
    use crate::capture::CaptureLimits;
    use crate::worker_clone::WorkerClone;

    /// A run's clone and a stand-in for Podman: a script that notes the command of each call and
    /// answers it as Podman does, but for `lines` (the arms of a shell `case` on the command).
    struct Fake {
        tmp: tempfile::TempDir,
        work: WorkerClone,
    }

    impl Fake {
        fn new(lines: &str) -> Self {
            let tmp = tempfile::tempdir().expect("tempdir");
            let work = tmp.path().join("work");
            std::fs::create_dir(&work).expect("work");
            let log = tmp.path().join("calls");
            let script = format!(
                "#!/bin/sh
echo \"$1\" >> '{}'
case \"$1\" in
{lines}
info) echo true;;
                 run) echo the-container;;
wait) echo 0;;
esac
",
                log.display()
            );
            let program = tmp.path().join("podman");
            std::fs::write(&program, script).expect("script");
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))
                .expect("chmod");
            Self {
                work: WorkerClone::at(work),
                tmp,
            }
        }

        async fn capture(&self) -> Result<Capture, CaptureError> {
            let program = self.tmp.path().join("podman");
            let capturer = PodmanCapturer::new(program.to_string_lossy(), "img");
            self.capture_with(&capturer, CaptureLimits::default()).await
        }

        async fn capture_with(
            &self,
            capturer: &PodmanCapturer,
            limits: CaptureLimits,
        ) -> Result<Capture, CaptureError> {
            capturer
                .capture(&CaptureSpec {
                    run: RunId::new(),
                    work: &self.work,
                    out: self.tmp.path().join("captures/r"),
                    base: "a".repeat(40),
                    branch: "story/ED-12".to_owned(),
                    limits,
                })
                .await
        }

        fn calls(&self) -> Vec<String> {
            let log = std::fs::read_to_string(self.tmp.path().join("calls")).unwrap_or_default();
            log.lines().map(str::to_owned).collect()
        }
    }

    // A missing image, or a Podman that cannot make the container: the worker's clone was never
    // looked at, so this is no failure of it.
    // AC: TU-05.4
    #[tokio::test]
    async fn a_container_that_never_started_is_told_apart_from_one_that_failed() {
        let fake = Fake::new("run) echo 'no such image' >&2; exit 125;;");
        let never = fake.capture().await;
        assert!(
            matches!(&never, Err(CaptureError::Start(e)) if e.to_string().contains("no such image")),
            "{never:?}"
        );
        let fake = Fake::new(
            "wait) echo 2;;
logs) echo 'loom: capture: no' >&2;;",
        );
        let failed = fake.capture().await;
        assert!(
            matches!(&failed, Err(CaptureError::Failed { code: Some(2), stderr }) if stderr.contains("no")),
            "{failed:?}"
        );
    }

    // A host that is slow to start a container has used up its own time, not the worker's.
    // AC: TU-05.4
    #[tokio::test]
    async fn a_slow_start_costs_the_worker_nothing() {
        let limits = CaptureLimits {
            timeout: Duration::from_secs(1),
            ..CaptureLimits::default()
        };
        let program = |fake: &Fake| fake.tmp.path().join("podman").display().to_string();
        let fake = Fake::new("run) sleep 2; echo the-container;;");
        let capturer = PodmanCapturer::new(program(&fake), "img");
        // The command ran to its end; the fake leaves the folder empty.
        let slow = fake.capture_with(&capturer, limits).await;
        assert!(matches!(slow, Err(CaptureError::Invalid(_))), "{slow:?}");
        // From the start on the time is the worker's.
        let fake = Fake::new("wait) sleep 30;;");
        let capturer = PodmanCapturer::new(program(&fake), "img");
        let late = fake.capture_with(&capturer, limits).await;
        assert!(matches!(late, Err(CaptureError::Timeout(_))), "{late:?}");
        // A start past its own limit says nothing of the worker.
        let fake = Fake::new("run) sleep 30; echo the-container;;");
        let mut capturer = PodmanCapturer::new(program(&fake), "img");
        capturer.start_limit = Duration::from_millis(200);
        let never = fake.capture_with(&capturer, limits).await;
        assert!(
            matches!(
                never,
                Err(CaptureError::Start(PodmanError::TimedOut { .. }))
            ),
            "{never:?}"
        );
    }

    // What a capture cut off in between left under the name would stop every later one.
    // AC: TU-05.4
    #[tokio::test]
    async fn a_container_an_earlier_capture_left_is_removed_first() {
        let fake = Fake::new("");
        // The folder stays empty: nothing was captured.
        let empty = fake.capture().await;
        assert!(matches!(empty, Err(CaptureError::Invalid(_))), "{empty:?}");
        assert_eq!(fake.calls(), ["info", "ps", "rm", "run", "wait", "rm"]);
    }

    // As long as its container may run, the capture's folder is not Loom's to open up or remove, so
    // that is what the capture says, whatever the command in it said.
    // AC: TU-05.4
    #[tokio::test]
    async fn a_container_that_cannot_be_removed_is_what_the_capture_says() {
        let fake = Fake::new(
            "wait) echo 2;;
rm) [ -d \"$(dirname \"$0\")/captures\" ] && exit 1;;",
        );
        let stays = fake.capture().await;
        assert!(matches!(stays, Err(CaptureError::Podman(_))), "{stays:?}");
    }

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
