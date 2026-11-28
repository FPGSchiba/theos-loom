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
    run_within(cwd, args, None).await
}

/// Like [`run`], but kills git and returns [`GitError::TimedOut`] when it has not ended
/// within `limit`.
pub(crate) async fn run_limited(
    cwd: Option<&Path>,
    args: &[&OsStr],
    limit: Duration,
) -> Result<String, GitError> {
    run_within(cwd, args, Some(limit)).await
}

async fn run_within(
    cwd: Option<&Path>,
    args: &[&OsStr],
    limit: Option<Duration>,
) -> Result<String, GitError> {
    let mut command = Command::new("git");
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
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
