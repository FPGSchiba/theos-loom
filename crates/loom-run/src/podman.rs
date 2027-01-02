//! The Podman command line (R-a), run through `tokio::process`: one method per call Loom makes,
//! so every call can be copied into a shell to debug. Linux only (D2).

use std::future::Future;
use std::process::Stdio;
use std::time::Duration;

use thiserror::Error;
use tokio::io::AsyncReadExt;
use tokio::process::Command;
use tokio::time::{Instant, timeout_at};

/// A Podman call that did not run or did not succeed.
#[derive(Debug, Error)]
pub enum PodmanError {
    /// The Podman binary could not be started.
    #[error("could not start `{command}`: {source}")]
    Spawn {
        /// The command line, for the message.
        command: String,
        /// The operating system's error.
        #[source]
        source: std::io::Error,
    },
    /// Podman ran and exited with an error.
    #[error("`{command}` failed ({code:?}): {stderr}")]
    Failed {
        /// The command line, for the message.
        command: String,
        /// The exit code, when it had one.
        code: Option<i32>,
        /// What Podman wrote to stderr, trimmed.
        stderr: String,
    },
    /// Podman answered something this module cannot read.
    #[error("`{command}` printed {output:?}, which is not what was expected")]
    Unexpected {
        /// The command line, for the message.
        command: String,
        /// What it printed.
        output: String,
    },
    /// A call did not end by its deadline; it was killed.
    #[error("`{what}` did not end in time")]
    TimedOut {
        /// What was called.
        what: String,
    },
}

impl PodmanError {
    /// What Podman said, without the command line, which is long and would push it out of a text
    /// that is cut (a fault's).
    #[must_use]
    pub fn said(&self) -> String {
        match self {
            Self::Failed { code, stderr, .. } => format!("podman failed ({code:?}): {stderr}"),
            Self::Spawn { .. } | Self::Unexpected { .. } | Self::TimedOut { .. } => {
                self.to_string()
            }
        }
    }
}

/// Runs `call` until `deadline`; past it, the call is dropped, which kills its Podman process,
/// and the error is [`PodmanError::TimedOut`] naming `what`.
///
/// # Errors
/// The call's own error, or [`PodmanError::TimedOut`].
pub async fn within<T>(
    deadline: Instant,
    what: &str,
    call: impl Future<Output = Result<T, PodmanError>>,
) -> Result<T, PodmanError> {
    timeout_at(deadline, call).await.unwrap_or_else(|_| {
        Err(PodmanError::TimedOut {
            what: what.to_owned(),
        })
    })
}

/// The Podman CLI at one path, with extra environment variables for every call.
///
/// The variables are set on the Podman process, never on its command line: `--env NAME`
/// then copies them into a container without their values showing in `ps`. Its `Debug` shows
/// their names only.
#[derive(Clone)]
pub struct Podman {
    program: String,
    env: Vec<(String, String)>,
}

impl std::fmt::Debug for Podman {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<&str> = self.env.iter().map(|(name, _)| name.as_str()).collect();
        f.debug_struct("Podman")
            .field("program", &self.program)
            .field("env", &names)
            .finish()
    }
}

impl Podman {
    /// The Podman at `program` (a path, or a name looked up in `PATH`).
    #[must_use]
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            env: Vec::new(),
        }
    }

    /// Sets an environment variable on every Podman process.
    #[must_use]
    pub fn with_env(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.push((name.into(), value.into()));
        self
    }

    /// A command for `podman <args>`, with the environment set, no stdin, and killed when it is
    /// dropped. Callers that stream its output set the pipes themselves.
    #[must_use]
    pub fn command<S: AsRef<str>>(&self, args: &[S]) -> Command {
        let mut command = Command::new(&self.program);
        command
            .args(args.iter().map(AsRef::as_ref))
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .kill_on_drop(true);
        command
    }

    fn line<S: AsRef<str>>(&self, args: &[S]) -> String {
        let args: Vec<&str> = args.iter().map(AsRef::as_ref).collect();
        format!("{} {}", self.program, args.join(" "))
    }

    /// Runs `podman <args>` and returns its trimmed stdout.
    ///
    /// # Errors
    /// [`PodmanError::Spawn`] or [`PodmanError::Failed`].
    pub async fn output<S: AsRef<str>>(&self, args: &[S]) -> Result<String, PodmanError> {
        let line = self.line(args);
        tracing::debug!(command = %line, "podman");
        let output = self
            .command(args)
            .output()
            .await
            .map_err(|source| PodmanError::Spawn {
                command: line.clone(),
                source,
            })?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        } else {
            Err(PodmanError::Failed {
                command: line,
                code: output.status.code(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            })
        }
    }

    /// Whether Podman runs rootless.
    ///
    /// # Errors
    /// The call's error, or [`PodmanError::Unexpected`] for an answer other than `true`/`false`.
    pub async fn is_rootless(&self) -> Result<bool, PodmanError> {
        let args = ["info", "--format", "{{.Host.Security.Rootless}}"];
        match self.output(&args).await?.as_str() {
            "true" => Ok(true),
            "false" => Ok(false),
            other => Err(PodmanError::Unexpected {
                command: self.line(&args),
                output: other.to_owned(),
            }),
        }
    }

    /// `podman run -d <args>`; returns the new container's id.
    ///
    /// # Errors
    /// The call's error.
    pub async fn run_detached(&self, args: &[String]) -> Result<String, PodmanError> {
        let mut all = vec!["run".to_owned(), "-d".to_owned()];
        all.extend(args.iter().cloned());
        self.output(&all).await
    }

    /// `podman wait <id>`: waits for the container to end and returns its exit code.
    ///
    /// # Errors
    /// The call's error, or [`PodmanError::Unexpected`] when the answer is not a number.
    pub async fn wait(&self, id: &str) -> Result<i32, PodmanError> {
        let args = ["wait", id];
        let out = self.output(&args).await?;
        out.parse().map_err(|_| PodmanError::Unexpected {
            command: self.line(&args),
            output: out,
        })
    }

    /// The first `cap` bytes of what the container `id` wrote to stderr in its last `lines`
    /// lines (`podman logs --tail`). The rest is never read: Podman is killed once `cap` bytes
    /// are in.
    ///
    /// # Errors
    /// [`PodmanError::Spawn`] when Podman can't start, [`PodmanError::Failed`] when it fails
    /// without writing anything.
    pub async fn stderr_of(
        &self,
        id: &str,
        lines: usize,
        cap: u64,
    ) -> Result<Vec<u8>, PodmanError> {
        let tail = lines.to_string();
        let args = ["logs", "--tail", &tail, id];
        let line = self.line(&args);
        let spawn = |source| PodmanError::Spawn {
            command: line.clone(),
            source,
        };
        let mut child = self
            .command(&args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(spawn)?;
        let mut bytes = Vec::new();
        if let Some(stderr) = child.stderr.take() {
            stderr
                .take(cap)
                .read_to_end(&mut bytes)
                .await
                .map_err(spawn)?;
        }
        // What is left stays unread: end a Podman that still writes.
        let _ = child.start_kill();
        let status = child.wait().await.map_err(spawn)?;
        if bytes.is_empty() && !status.success() {
            return Err(PodmanError::Failed {
                command: line,
                code: status.code(),
                stderr: String::new(),
            });
        }
        Ok(bytes)
    }

    /// The ids of the running containers with `label` (`key=value`).
    ///
    /// # Errors
    /// The call's error.
    pub async fn running_by_label(&self, label: &str) -> Result<Vec<String>, PodmanError> {
        let filter = format!("label={label}");
        let out = self
            .output(&["ps", "--quiet", "--no-trunc", "--filter", &filter])
            .await?;
        Ok(lines(&out))
    }

    /// A command for `podman exec [-i] <id> <args>`; `-i` when `stdin` is to be attached.
    #[must_use]
    pub fn exec(&self, id: &str, args: &[String], stdin: bool) -> Command {
        let mut all = vec!["exec".to_owned()];
        if stdin {
            all.push("-i".to_owned());
        }
        all.push(id.to_owned());
        all.extend(args.iter().cloned());
        tracing::debug!(command = %self.line(&all), "podman");
        self.command(&all)
    }

    /// `podman stop --time <time> <id>`: SIGTERM, then SIGKILL after `time`.
    ///
    /// # Errors
    /// The call's error.
    pub async fn stop(&self, id: &str, time: Duration) -> Result<(), PodmanError> {
        let secs = time.as_secs().to_string();
        self.output(&["stop", "--ignore", "--time", &secs, id])
            .await
            .map(drop)
    }

    /// `podman rm --force` of `ids` (ids or names) without waiting; a container that is gone is
    /// no error.
    ///
    /// # Errors
    /// The call's error.
    pub async fn rm_force(&self, ids: &[String]) -> Result<(), PodmanError> {
        let mut args: Vec<String> = ["rm", "--force", "--ignore", "--time", "0"]
            .map(str::to_owned)
            .to_vec();
        args.extend(ids.iter().cloned());
        self.output(&args).await.map(drop)
    }

    /// `podman rm --force` of every container, running or not, with `label` (`key=value`, or
    /// `key` for any value), without waiting; none is no error.
    ///
    /// # Errors
    /// The call's error.
    pub async fn rm_by_label(&self, label: &str) -> Result<(), PodmanError> {
        let filter = format!("label={label}");
        self.output(&[
            "rm", "--force", "--ignore", "--time", "0", "--filter", &filter,
        ])
        .await
        .map(drop)
    }

    /// Removes every network with `label` (`key=value`, or `key`) that no container uses
    /// (`podman network prune`); none is no error.
    ///
    /// # Errors
    /// The call's error.
    pub async fn network_prune_by_label(&self, label: &str) -> Result<(), PodmanError> {
        let filter = format!("label={label}");
        self.output(&["network", "prune", "--force", "--filter", &filter])
            .await
            .map(drop)
    }

    /// The id of the image the container `id` runs (`podman inspect`), so a tag moved since
    /// the container started does not change what is recorded (R-l).
    ///
    /// # Errors
    /// The call's error.
    pub async fn container_image(&self, id: &str) -> Result<String, PodmanError> {
        self.output(&["inspect", "--format", "{{.Image}}", id])
            .await
    }

    /// Creates an internal network (no route out) named `name`, with `label` (`key=value`).
    ///
    /// # Errors
    /// The call's error.
    pub async fn network_create_internal(
        &self,
        name: &str,
        label: &str,
    ) -> Result<(), PodmanError> {
        self.output(&["network", "create", "--internal", "--label", label, name])
            .await
            .map(drop)
    }

    /// Creates the network `name` with a route out, unless it exists. Two callers at once are
    /// no error: when the create fails, the network existing is success.
    ///
    /// # Errors
    /// The call's error.
    pub async fn network_ensure(&self, name: &str) -> Result<(), PodmanError> {
        if self.network_exists(name).await? {
            return Ok(());
        }
        match self.output(&["network", "create", name]).await {
            Ok(_) => Ok(()),
            Err(error) => match self.network_exists(name).await {
                Ok(true) => Ok(()),
                _ => Err(error),
            },
        }
    }

    /// Whether the network `name` exists (`podman network exists`: exit 0 yes, 1 no).
    ///
    /// # Errors
    /// The call's error, when it is neither.
    pub async fn network_exists(&self, name: &str) -> Result<bool, PodmanError> {
        match self.output(&["network", "exists", name]).await {
            Ok(_) => Ok(true),
            Err(PodmanError::Failed { code: Some(1), .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Removes the network `name`, and any container still on it.
    ///
    /// # Errors
    /// The call's error.
    pub async fn network_rm(&self, name: &str) -> Result<(), PodmanError> {
        self.output(&["network", "rm", "--force", name])
            .await
            .map(drop)
    }

    /// A command for `podman logs --follow <id>`; the caller pipes its output.
    #[must_use]
    pub fn logs_follow(&self, id: &str) -> Command {
        let args = ["logs", "--follow", id];
        tracing::debug!(command = %self.line(&args), "podman");
        self.command(&args)
    }

    /// The ids of every container, running or not, with `label` (`key=value`).
    ///
    /// # Errors
    /// The call's error.
    pub async fn ls_by_label(&self, label: &str) -> Result<Vec<String>, PodmanError> {
        let filter = format!("label={label}");
        let out = self
            .output(&["ps", "--all", "--quiet", "--no-trunc", "--filter", &filter])
            .await?;
        Ok(lines(&out))
    }

    /// The names of every network with `label` (`key=value`, or `key`).
    ///
    /// # Errors
    /// The call's error.
    pub async fn networks_by_label(&self, label: &str) -> Result<Vec<String>, PodmanError> {
        let filter = format!("label={label}");
        let out = self
            .output(&["network", "ls", "--quiet", "--filter", &filter])
            .await?;
        Ok(lines(&out))
    }
}

fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    use super::*;

    /// A stand-in `podman` in `dir` that logs its arguments to `calls.log` and runs `body`.
    fn stand_in(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("podman");
        let log = dir.join("calls.log");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\n{body}\n",
            log.display()
        );
        std::fs::write(&path, script).expect("write the stand-in");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        path
    }

    // R-l: the id the container runs, not what its tag points at now.
    #[tokio::test]
    async fn the_image_id_is_the_one_the_container_runs() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let program = stand_in(tmp.path(), "echo sha256:abc");
        let podman = Podman::new(program.display().to_string());

        let id = podman.container_image("c1").await.expect("inspect runs");

        assert_eq!(id, "sha256:abc");
        let calls = std::fs::read_to_string(tmp.path().join("calls.log")).expect("log");
        assert_eq!(calls.trim(), "inspect --format {{.Image}} c1");
    }

    #[tokio::test]
    async fn wait_returns_the_exit_code() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let podman = Podman::new(stand_in(tmp.path(), "echo 3").display().to_string());
        assert_eq!(podman.wait("c1").await.expect("wait runs"), 3);
        let odd = Podman::new(stand_in(tmp.path(), "echo gone").display().to_string());
        assert!(matches!(
            odd.wait("c1").await,
            Err(PodmanError::Unexpected { .. })
        ));
        let calls = std::fs::read_to_string(tmp.path().join("calls.log")).expect("log");
        assert_eq!(calls.lines().next(), Some("wait c1"));
    }

    #[tokio::test]
    async fn running_containers_are_listed_by_label() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let podman = Podman::new(stand_in(tmp.path(), "echo a; echo b").display().to_string());
        let ids = podman
            .running_by_label("loom.run=r")
            .await
            .expect("ps runs");
        assert_eq!(ids, ["a", "b"]);
        let calls = std::fs::read_to_string(tmp.path().join("calls.log")).expect("log");
        assert_eq!(
            calls.trim(),
            "ps --quiet --no-trunc --filter label=loom.run=r"
        );
    }

    #[tokio::test]
    async fn the_stderr_of_a_container_is_read() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let podman = Podman::new(
            stand_in(tmp.path(), "echo out; echo 'loom: capture: no' >&2")
                .display()
                .to_string(),
        );
        let err = podman.stderr_of("c1", 20, 1000).await.expect("logs runs");
        assert_eq!(err, b"loom: capture: no\n");
        let cut = podman.stderr_of("c1", 20, 5).await.expect("logs runs");
        assert_eq!(cut, b"loom:");
        let calls = std::fs::read_to_string(tmp.path().join("calls.log")).expect("log");
        assert_eq!(calls.lines().next(), Some("logs --tail 20 c1"));
        let failing = Podman::new(stand_in(tmp.path(), "exit 1").display().to_string());
        assert!(failing.stderr_of("c1", 20, 5).await.is_err());
    }

    #[tokio::test]
    async fn a_container_that_writes_without_end_is_read_only_up_to_the_cap() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let podman = Podman::new(stand_in(tmp.path(), "yes x >&2").display().to_string());
        let read = tokio::time::timeout(Duration::from_secs(20), podman.stderr_of("c1", 20, 4096))
            .await
            .expect("it ends")
            .expect("logs runs");
        assert_eq!(read.len(), 4096);
    }

    #[test]
    fn lines_skips_blank_ones() {
        assert_eq!(lines("a\n\n b \n"), vec!["a".to_owned(), "b".to_owned()]);
        assert_eq!(lines(""), Vec::<String>::new());
    }

    #[test]
    fn exec_attaches_stdin_only_when_asked() {
        let podman = Podman::new("podman");
        let args = vec!["--version".to_owned()];
        let with = podman.exec("c1", &args, true);
        let without = podman.exec("c1", &args, false);
        let rendered = |c: &Command| {
            c.as_std()
                .get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(rendered(&with), ["exec", "-i", "c1", "--version"]);
        assert_eq!(rendered(&without), ["exec", "c1", "--version"]);
    }

    #[test]
    fn debug_shows_env_names_never_values() {
        let podman = Podman::new("podman").with_env("GH_TOKEN", "s3cr3t-value");
        let text = format!("{podman:?}");
        assert!(text.contains("GH_TOKEN"), "{text}");
        assert!(!text.contains("s3cr3t"), "{text}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_past_its_deadline_times_out() {
        let deadline = Instant::now() + Duration::from_secs(1);
        let result: Result<(), PodmanError> =
            within(deadline, "podman stop", std::future::pending()).await;
        assert!(
            matches!(&result, Err(PodmanError::TimedOut { what }) if what == "podman stop"),
            "{result:?}"
        );
        let quick = within(deadline, "x", async { Ok::<_, PodmanError>(7) }).await;
        assert_eq!(quick.ok(), Some(7));
    }
}
