//! Runs the `git` command line (T5) through `tokio::process`.

use std::ffi::OsStr;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};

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
pub(crate) async fn run(cwd: Option<&Path>, args: &[&OsStr]) -> Result<String, GitError> {
    run_within(cwd, args, None, &[]).await
}

/// How long fetching a mirror may take in all; the mirror's lock is held meanwhile.
pub(crate) const FETCH_LIMIT: Duration = Duration::from_secs(300);
/// How long a first clone (a mirror, a kit version) may take in all; its lock is held
/// meanwhile. Longer than [`FETCH_LIMIT`], as a first clone moves the whole history; a clone
/// that is still moving data is not cut short by the low-speed limit alone, so this bounds a
/// server that trickles just above it.
pub(crate) const CLONE_LIMIT: Duration = Duration::from_mins(30);
/// Git's low-speed limits: below 1 KiB/s for 60 s ends a transfer. Set through git's
/// `GIT_CONFIG_*` variables, so the command line in an error stays the one Loom ran.
const LOW_SPEED: [(&str, &str); 5] = [
    ("GIT_CONFIG_COUNT", "2"),
    ("GIT_CONFIG_KEY_0", "http.lowSpeedLimit"),
    ("GIT_CONFIG_VALUE_0", "1024"),
    ("GIT_CONFIG_KEY_1", "http.lowSpeedTime"),
    ("GIT_CONFIG_VALUE_1", "60"),
];

/// Runs a git command that reaches a remote (fetch, clone): with git's low-speed limits, so a
/// stalled HTTPS transfer ends, and killed with [`GitError::TimedOut`] when it has not ended
/// within `limit`. Every network call of Loom goes through here.
///
/// Only git itself is killed on a time-out; a helper of it (`git-remote-https`,
/// `index-pack`) may wind down a moment later. Callers clone into a `.partial` directory they
/// discard, and run with `--git-dir` rather than inside a repository, so that is harmless.
pub(crate) async fn run_network(
    cwd: Option<&Path>,
    args: &[&OsStr],
    limit: Duration,
) -> Result<String, GitError> {
    run_within(cwd, args, Some(limit), &LOW_SPEED).await
}

async fn run_within(
    cwd: Option<&Path>,
    args: &[&OsStr],
    limit: Option<Duration>,
    env: &[(&str, &str)],
) -> Result<String, GitError> {
    let mut command = Command::new("git");
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let line = || {
        let rendered: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
        format!("git {}", rendered.join(" "))
    };
    let spawn_error = |source| GitError::Spawn {
        command: line(),
        source,
    };
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;
    let output = match limit {
        Some(limit) => {
            if let Ok(output) = tokio::time::timeout(limit, collect(&mut child)).await {
                output
            } else {
                // Kill git and wait for it to exit.
                if let Err(error) = child.kill().await {
                    tracing::warn!(%error, command = %line(), "could not kill a timed-out git");
                }
                return Err(GitError::TimedOut {
                    command: line(),
                    limit,
                });
            }
        }
        None => collect(&mut child).await,
    }
    .map_err(spawn_error)?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(GitError::Failed {
            command: line(),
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
pub(crate) async fn run_str(cwd: Option<&Path>, args: &[&str]) -> Result<String, GitError> {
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
}
