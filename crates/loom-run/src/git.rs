//! Runs the `git` command line (T5) through `tokio::process`.

use std::ffi::OsStr;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};

use crate::procgroup::{self, GroupKill};

/// A git command that did not run or did not succeed.
#[derive(Debug, Error)]
pub enum GitError {
    /// The `git` binary could not be started.
    #[error("could not start `{command}`: {source}")]
    Spawn {
        /// The command line, for the message.
        command: String,
        /// The operating system's error.
        #[source]
        source: std::io::Error,
    },
    /// Git ran and exited with an error.
    #[error("`{command}` failed ({status}): {stderr}")]
    Failed {
        /// The command line, for the message.
        command: String,
        /// The exit status.
        status: std::process::ExitStatus,
        /// What git wrote to stderr, trimmed.
        stderr: String,
    },
    /// Git did not end within its time limit and was killed.
    #[error("`{command}` did not end within {limit:?}")]
    TimedOut {
        /// The command line, for the message.
        command: String,
        /// The limit it ran into.
        limit: Duration,
    },
}

/// Runs `git <args>` (in `cwd` when given) and returns trimmed stdout.
///
/// Prompts for credentials are off, so a missing credential fails instead of waiting.
///
/// # Errors
/// [`GitError`] when git cannot start or exits with an error.
pub async fn run(cwd: Option<&Path>, args: &[&OsStr]) -> Result<String, GitError> {
    let raw = execute(command(cwd, args, &[]), &display(args), None).await?;
    Ok(trimmed(&raw))
}

/// Runs `git <args>` (in `cwd` when given) and returns stdout as it is: not trimmed, not decoded.
/// For file content, where a trailing newline or a byte that is not UTF-8 matters.
///
/// # Errors
/// As [`run`].
pub async fn run_bytes(cwd: Option<&Path>, args: &[&OsStr]) -> Result<Vec<u8>, GitError> {
    execute(command(cwd, args, &[]), &display(args), None).await
}

/// stdout as trimmed text.
fn trimmed(raw: &[u8]) -> String {
    String::from_utf8_lossy(raw).trim().to_owned()
}

/// How long fetching a mirror may take in all; the mirror's lock is held meanwhile.
pub const FETCH_LIMIT: Duration = Duration::from_secs(300);
/// How long a first clone (a mirror, a kit version) may take in all; its lock is held
/// meanwhile. Longer than [`FETCH_LIMIT`], as a first clone moves the whole history; a clone
/// that is still moving data is not cut short by the low-speed limit alone, so this bounds a
/// server that trickles just above it.
pub const CLONE_LIMIT: Duration = Duration::from_mins(30);
/// The config every network call runs with:
/// - git's low-speed limits: below 1 KiB/s for 60 s ends a transfer;
/// - automatic maintenance (`gc --auto`, `maintenance run --auto`, which a fetch starts) runs
///   attached, not detached: it ends inside the call, under the mirror's lock and the call's
///   time limit, and never repacks a mirror that the next run's clone is copying.
///
/// Passed as `-c key=value` before the subcommand, which git carries in
/// `GIT_CONFIG_PARAMETERS`: that adds to config the environment passes through
/// `GIT_CONFIG_COUNT` (a deployment's credentials or `http.extraHeader`) instead of replacing it.
const NETWORK_CONFIG: [(&str, &str); 4] = [
    ("http.lowSpeedLimit", "1024"),
    ("http.lowSpeedTime", "60"),
    ("gc.autoDetach", "false"),
    ("maintenance.autoDetach", "false"),
];

/// Runs a git command that reaches a remote (fetch, clone): with git's low-speed limits, so a
/// stalled HTTPS transfer ends, and killed with [`GitError::TimedOut`] when it has not ended
/// within `limit`. Every network call of Loom goes through here.
///
/// On Unix, git runs in a process group of its own (`procgroup`): a time-out, or a cancel
/// that drops the call, kills that whole group, git and every process it started (its helpers
/// `git-remote-https` and `index-pack`, and attached auto maintenance: `gc`, `repack`,
/// `pack-objects`), so none of them works on a mirror after its lock is released. On Windows
/// only git itself is killed; production runs on Linux.
///
/// # Errors
/// [`GitError`], among them [`GitError::TimedOut`] when `limit` passes.
pub async fn run_network(
    cwd: Option<&Path>,
    args: &[&OsStr],
    limit: Duration,
) -> Result<String, GitError> {
    let raw = execute(network_command(cwd, args), &display(args), Some(limit)).await?;
    Ok(trimmed(&raw))
}

/// Like [`run_network`], with `env` added to git's environment: how a caller hands git a
/// credential without it being an argument (an argument shows in `ps` and in error messages).
///
/// # Errors
/// As [`run_network`].
pub async fn run_network_env(
    cwd: Option<&Path>,
    args: &[&OsStr],
    limit: Duration,
    env: &[(String, String)],
) -> Result<String, GitError> {
    let mut command = network_command(cwd, args);
    command.envs(env.iter().map(|(k, v)| (k, v)));
    let raw = execute(command, &display(args), Some(limit)).await?;
    Ok(trimmed(&raw))
}

/// Runs `git <args>` in `cwd`, a repository that somebody else controls (a worker's clone), so
/// that nothing in it can run a program as Loom.
///
/// Git's environment is cleared down to `PATH` and `LANG` (no credential, no `GIT_*` variable of
/// Loom's), the system and global configuration are off, and `-c` overrides, which beat the
/// repository's own configuration, switch off what the repository could use to run something:
/// `core.alternateRefsCommand` (run by `upload-pack` for a repository with alternates),
/// `core.hooksPath` and `protocol.ext.allow`. Unix only (`/dev/null`).
///
/// # Errors
/// [`GitError`], among them [`GitError::TimedOut`] when `limit` passes.
pub async fn run_isolated(
    cwd: Option<&Path>,
    args: &[&OsStr],
    limit: Duration,
) -> Result<String, GitError> {
    const OVERRIDES: [(&str, &str); 3] = [
        ("core.alternateRefsCommand", ""),
        ("core.hooksPath", "/dev/null"),
        ("protocol.ext.allow", "never"),
    ];
    let mut command = command(cwd, args, &OVERRIDES);
    procgroup::isolate(&mut command);
    command
        .env_clear()
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("LANG", "C");
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    let raw = execute(command, &display(args), Some(limit)).await?;
    Ok(trimmed(&raw))
}

/// The command [`run_network`] runs.
fn network_command(cwd: Option<&Path>, args: &[&OsStr]) -> Command {
    let mut command = command(cwd, args, &NETWORK_CONFIG);
    procgroup::isolate(&mut command);
    command
}

/// `git -c <key=value>… <args>` in `cwd`, with prompts off and stdin closed. Errors show the
/// command without the `-c` pairs: [`display`] of `args`.
fn command(cwd: Option<&Path>, args: &[&OsStr], config: &[(&str, &str)]) -> Command {
    let mut command = Command::new("git");
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    for (key, value) in config {
        command.arg("-c").arg(format!("{key}={value}"));
    }
    command
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .kill_on_drop(true);
    command
}

/// The command line `git <args>` as Loom meant it, for messages.
fn display(args: &[&OsStr]) -> String {
    let rendered: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
    format!("git {}", rendered.join(" "))
}

/// Runs `command` (shown as `line` in errors), killed after `limit` when given. When the child
/// leads a process group of its own (`procgroup::isolate`), a time-out or a drop of this
/// future kills the whole group.
async fn execute(
    mut command: Command,
    line: &str,
    limit: Option<Duration>,
) -> Result<Vec<u8>, GitError> {
    let spawn_error = |source| GitError::Spawn {
        command: line.to_owned(),
        source,
    };
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;
    // Made before `child` is waited for, and dropped before it: on a drop of this future, the
    // group dies. `collect` may reap git while a grandchild still holds stdout; the kill then
    // targets a group whose leader is gone, which stays correct: Linux does not reuse a pid
    // that is still in use as a live process group id.
    let mut group = GroupKill::new(&child);
    let output = match limit {
        Some(limit) => {
            if let Ok(output) = tokio::time::timeout(limit, collect(&mut child)).await {
                output
            } else {
                // Kill git with all it started, then wait for git to exit.
                group.kill();
                if let Err(error) = child.kill().await {
                    tracing::warn!(%error, command = %line, "could not kill a timed-out git");
                }
                return Err(GitError::TimedOut {
                    command: line.to_owned(),
                    limit,
                });
            }
        }
        None => collect(&mut child).await,
    }
    .map_err(spawn_error)?;
    group.disarm();
    if output.status.success() {
        Ok(output.stdout)
    } else {
        Err(GitError::Failed {
            command: line.to_owned(),
            status: output.status,
            stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }
}

/// Reads all of `child`'s stdout and stderr and waits for it to exit.
async fn collect(child: &mut Child) -> std::io::Result<Output> {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let (out, err, status) = tokio::join!(
        read_all(child.stdout.take(), &mut stdout),
        read_all(child.stderr.take(), &mut stderr),
        child.wait()
    );
    out?;
    err?;
    Ok(Output {
        status: status?,
        stdout,
        stderr,
    })
}

async fn read_all(pipe: Option<impl AsyncRead + Unpin>, into: &mut Vec<u8>) -> std::io::Result<()> {
    match pipe {
        Some(mut pipe) => pipe.read_to_end(into).await.map(drop),
        None => Ok(()),
    }
}

/// Runs git with `&str` arguments, for the common case.
///
/// # Errors
/// As [`run`].
pub async fn run_str(cwd: Option<&Path>, args: &[&str]) -> Result<String, GitError> {
    let os: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    run(cwd, &os).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_network_call_carries_the_low_speed_limits() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let limit = Duration::from_secs(30);
        let speed = run_network(
            Some(tmp.path()),
            &[
                "config".as_ref(),
                "--get".as_ref(),
                "http.lowSpeedLimit".as_ref(),
            ],
            limit,
        )
        .await
        .expect("git config runs");
        let time = run_network(
            Some(tmp.path()),
            &[
                "config".as_ref(),
                "--get".as_ref(),
                "http.lowSpeedTime".as_ref(),
            ],
            limit,
        )
        .await
        .expect("git config runs");
        assert_eq!((speed.as_str(), time.as_str()), ("1024", "60"));
    }

    #[tokio::test]
    async fn an_isolated_call_beats_the_repository_s_configuration_and_drops_the_environment() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let steps: [&[&str]; 2] = [
            &["init", "-q"],
            &["config", "core.alternateRefsCommand", "touch pwned"],
        ];
        for args in steps {
            let os: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
            run(Some(tmp.path()), &os).await.expect("git runs");
        }
        let seen = run_isolated(
            Some(tmp.path()),
            &["config".as_ref(), "core.alternateRefsCommand".as_ref()],
            Duration::from_secs(30),
        )
        .await
        .expect("git config runs");
        assert_eq!(seen, "", "the override wins over the repository's value");
    }

    #[tokio::test]
    async fn a_network_call_can_be_given_environment_variables() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let env = [
            ("GIT_CONFIG_COUNT".to_owned(), "1".to_owned()),
            ("GIT_CONFIG_KEY_0".to_owned(), "loom.test".to_owned()),
            ("GIT_CONFIG_VALUE_0".to_owned(), "from-env".to_owned()),
        ];
        let value = run_network_env(
            Some(tmp.path()),
            &["config".as_ref(), "--get".as_ref(), "loom.test".as_ref()],
            Duration::from_secs(30),
            &env,
        )
        .await
        .expect("git config runs");
        assert_eq!(value, "from-env");
    }

    #[tokio::test]
    async fn a_network_call_runs_auto_maintenance_attached() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mut detach = Vec::new();
        for key in ["gc.autoDetach", "maintenance.autoDetach"] {
            let args = ["config".as_ref(), "--get".as_ref(), OsStr::new(key)];
            let value = run_network(Some(tmp.path()), &args, Duration::from_secs(30))
                .await
                .expect("git config runs");
            detach.push(value);
        }
        assert_eq!(detach, ["false", "false"]);
    }

    /// Runs `git config --get <key>` as a network call would, with config the environment
    /// already passes through git's `GIT_CONFIG_*` variables.
    async fn get_with_inherited_config(cwd: &Path, key: &str) -> String {
        let args = ["config".as_ref(), "--get".as_ref(), OsStr::new(key)];
        let mut command = network_command(Some(cwd), &args);
        command
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "loom.inherited")
            .env("GIT_CONFIG_VALUE_0", "kept");
        let raw = execute(command, &display(&args), Some(Duration::from_secs(30)))
            .await
            .expect("git config runs");
        trimmed(&raw)
    }

    #[tokio::test]
    async fn run_bytes_keeps_the_output_untouched() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let args = ["version".as_ref()];
        let raw = run_bytes(Some(tmp.path()), &args).await.expect("git runs");
        assert!(
            raw.ends_with(
                b"
"
            ),
            "the trailing newline is kept"
        );
    }

    #[tokio::test]
    async fn a_network_call_keeps_config_the_environment_passes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let inherited = get_with_inherited_config(tmp.path(), "loom.inherited").await;
        let speed = get_with_inherited_config(tmp.path(), "http.lowSpeedLimit").await;
        assert_eq!((inherited.as_str(), speed.as_str()), ("kept", "1024"));
    }

    #[tokio::test]
    async fn a_network_call_past_its_limit_is_killed() {
        let tmp = tempfile::tempdir().expect("tempdir");
        // A server that accepts the connection and never answers.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = silent.local_addr().expect("addr").port();
        let url = format!("http://127.0.0.1:{port}/r.git");
        let args = ["ls-remote".as_ref(), "--".as_ref(), OsStr::new(&url)];

        let listed = tokio::time::timeout(
            Duration::from_secs(30),
            run_network(Some(tmp.path()), &args, Duration::from_secs(2)),
        )
        .await
        .expect("git ends within its limit");

        assert!(
            matches!(listed, Err(GitError::TimedOut { .. })),
            "{listed:?}"
        );
        drop(silent);
    }

    /// Whether process `pid` still runs (a zombie counts as gone: it runs no more code).
    #[cfg(target_os = "linux")]
    fn running(pid: &str) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            stat.rsplit(')')
                .next()
                .is_some_and(|rest| !rest.trim_start().starts_with('Z'))
        })
    }

    /// A network git whose shell alias leaves a grandchild (`sleep`) that writes its pid to
    /// `pidfile`, as attached auto maintenance leaves `gc`, `repack` and `pack-objects`.
    #[cfg(target_os = "linux")]
    fn git_with_grandchild(cwd: &Path, pidfile: &Path) -> (Command, String) {
        let alias = format!(
            "alias.linger=!sleep 60 & echo $! > '{}'; wait",
            pidfile.display()
        );
        let args = ["-c".as_ref(), OsStr::new(&alias), "linger".as_ref()];
        (network_command(Some(cwd), &args), display(&args))
    }

    /// Waits up to 10 s for `pidfile` and returns the pid in it.
    #[cfg(target_os = "linux")]
    async fn read_pid(pidfile: &Path) -> String {
        for _ in 0..100 {
            if let Ok(pid) = std::fs::read_to_string(pidfile)
                && !pid.trim().is_empty()
            {
                return pid.trim().to_owned();
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("no pid in {}", pidfile.display());
    }

    /// Waits up to 5 s for `pid` to stop running.
    #[cfg(target_os = "linux")]
    async fn ends(pid: &str) -> bool {
        for _ in 0..50 {
            if !running(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_timed_out_network_call_kills_what_git_started() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let pidfile = tmp.path().join("pid");
        let (command, line) = git_with_grandchild(tmp.path(), &pidfile);

        let ran = execute(command, &line, Some(Duration::from_secs(2))).await;

        assert!(matches!(ran, Err(GitError::TimedOut { .. })), "{ran:?}");
        let pid = read_pid(&pidfile).await;
        assert!(ends(&pid).await, "the grandchild {pid} still runs");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_dropped_network_call_kills_what_git_started() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let pidfile = tmp.path().join("pid");
        let (command, line) = git_with_grandchild(tmp.path(), &pidfile);
        let mut call = Box::pin(execute(command, &line, Some(Duration::from_secs(120))));

        let pid = tokio::select! {
            ran = &mut call => panic!("the call ended: {ran:?}"),
            pid = read_pid(&pidfile) => pid,
        };
        drop(call);

        assert!(ends(&pid).await, "the grandchild {pid} still runs");
    }
}
