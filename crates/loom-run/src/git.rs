//! Runs the `git` command line (T5) through `tokio::process`.

use std::ffi::OsStr;
use std::path::Path;
use std::process::{Output, Stdio};
use std::time::Duration;

use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};

use crate::procgroup::{self, GroupKill};
use crate::{clone_guard, git_env};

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
    /// The command names a path under a registered runs root: a worker's clone, on which Loom never
    /// runs git once the worker has started (spec §10.7, decision 0058). Not started.
    #[error("`{command}` refused: {path} is in a worker's clone")]
    WorkerClone {
        /// The command line, for the message.
        command: String,
        /// The path that resolves under the runs root.
        path: String,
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
    let command = configured(cwd, args, &[], &[], Guard::Checked)?;
    let raw = execute(command, &display(args), None).await?;
    Ok(trimmed(&raw))
}

/// [`run`] for the clone of a run before its worker starts ([`crate::UnstartedClone`], which makes
/// it and runs its setup): the guard still checks the command, but lets it name paths under that
/// run's own directory `run_dir`, and no other under the runs root.
pub(crate) async fn run_unstarted(
    run_dir: &Path,
    cwd: Option<&Path>,
    args: &[&OsStr],
) -> Result<String, GitError> {
    let command = configured(cwd, args, &[], &[], Guard::Unstarted(run_dir))?;
    let raw = execute(command, &display(args), None).await?;
    Ok(trimmed(&raw))
}

/// What a synchronous git ([`run_blocking`]) printed, and whether it succeeded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// True when git exited with status 0.
    pub ok: bool,
    /// Stdout as git wrote it.
    pub stdout: Vec<u8>,
    /// Stderr as text, trimmed.
    pub stderr: String,
}

/// Runs `git <args>` (in `cwd` when given) synchronously, without a time cap, and returns what it
/// printed whether it succeeded or not: for the checks inside the worker's container
/// (`CloneView`), where git on `/work` is the worker's own business and no runs root is
/// registered.
///
/// # Errors
/// [`GitError::WorkerClone`] when the guard refuses the command, [`GitError::Spawn`] when git
/// cannot start.
pub fn run_blocking(cwd: Option<&Path>, args: &[&OsStr]) -> Result<Ran, GitError> {
    admit(cwd, args, &[], Guard::Checked)?;
    let mut command = std::process::Command::new("git");
    git_env::isolate(&mut command);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    let out = command
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| GitError::Spawn {
            command: display(args),
            source,
        })?;
    Ok(Ran {
        ok: out.status.success(),
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
    })
}

/// Runs `git <args>` (in `cwd` when given) and returns stdout as it is: not trimmed, not decoded.
/// For file content, where a trailing newline or a byte that is not UTF-8 matters.
///
/// # Errors
/// As [`run`].
pub async fn run_bytes(cwd: Option<&Path>, args: &[&OsStr]) -> Result<Vec<u8>, GitError> {
    let command = configured(cwd, args, &[], &[], Guard::Checked)?;
    execute(command, &display(args), None).await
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
/// `GIT_CONFIG_PARAMETERS`: that adds to config a caller passes explicitly through
/// `GIT_CONFIG_COUNT` (a push's credential helper) instead of replacing it. Nothing of the kind is
/// inherited from Loom's environment (`git_env`).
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
    let command = network_command(cwd, args, &[])?;
    let raw = execute(command, &display(args), Some(limit)).await?;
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
    let env: Vec<(&OsStr, &OsStr)> = env
        .iter()
        .map(|(k, v)| (OsStr::new(k.as_str()), OsStr::new(v.as_str())))
        .collect();
    let command = network_command(cwd, args, &env)?;
    let raw = execute(command, &display(args), Some(limit)).await?;
    Ok(trimmed(&raw))
}

/// The caps a git command on untrusted data runs under (spec H5): a wall time and, on Linux, a
/// cap on its data memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// Past it, git and every process it started are killed ([`GitError::TimedOut`]).
    pub time: Duration,
    /// The most data memory (`RLIMIT_DATA`: heap and private writable mappings, not the packs git
    /// maps read-only) git and each process it starts may hold. Linux only.
    pub data_bytes: u64,
}

/// Runs `git <args>` (in `cwd` when given) under `caps`, for git that reads data a worker made (a
/// bundle): killed with its process group past `caps.time`, and on Linux started through
/// util-linux's `prlimit --data`, so a hostile pack that makes git allocate without end fails
/// instead of taking the host's memory. `prlimit` sets the limit and then `exec`s git, so the
/// limit holds for git and everything it starts; no `unsafe` `pre_exec` is needed. On other
/// systems (tests on Windows) only the time cap holds; production runs on Linux.
///
/// # Errors
/// [`GitError`], among them [`GitError::TimedOut`] when `caps.time` passes, and
/// [`GitError::Spawn`] when `prlimit` is not installed.
pub async fn run_capped(
    cwd: Option<&Path>,
    args: &[&OsStr],
    caps: Caps,
) -> Result<String, GitError> {
    let mut command = capped(cwd, args, caps, &[])?;
    procgroup::isolate(&mut command);
    let raw = execute(command, &capped_display(args), Some(caps.time)).await?;
    Ok(trimmed(&raw))
}

/// What a capped git gets besides its arguments: variables added to its environment (such as a
/// temporary `GIT_INDEX_FILE`) and bytes written to its stdin.
#[derive(Debug, Clone, Copy, Default)]
pub struct Input<'a> {
    /// Variables added to git's environment.
    pub env: &'a [(&'a str, &'a OsStr)],
    /// What git reads on stdin; `None` gives it no stdin.
    pub stdin: Option<&'a [u8]>,
}

/// [`run_capped`] with `input`: variables for git's environment and bytes for its stdin. Returns
/// git's stdout as it is.
///
/// # Errors
/// As [`run_capped`].
pub async fn run_capped_with(
    cwd: Option<&Path>,
    args: &[&OsStr],
    input: Input<'_>,
    caps: Caps,
) -> Result<Vec<u8>, GitError> {
    let env: Vec<(&OsStr, &OsStr)> = input
        .env
        .iter()
        .map(|(k, v)| (OsStr::new(*k), *v))
        .collect();
    let mut command = capped(cwd, args, caps, &env)?;
    procgroup::isolate(&mut command);
    if input.stdin.is_some() {
        command.stdin(Stdio::piped());
    }
    execute_with(command, &capped_display(args), Some(caps.time), input.stdin).await
}

/// How much output a bounded call ([`run_capped_bounded`]) may give: at most `records` records
/// (each ended by `separator`) and at most `bytes` bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bound {
    /// The most records.
    pub records: usize,
    /// The most bytes.
    pub bytes: u64,
    /// The byte that ends a record (`0` for `-z` output).
    pub separator: u8,
}

/// What a bounded call gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Bounded {
    /// Git ended within the bound; its whole stdout.
    Complete(Vec<u8>),
    /// Git's output went past the bound: git and what it started were killed then, and nothing it
    /// wrote is kept.
    Over,
}

/// The most of git's stderr a bounded call keeps for its error message.
const MAX_STDERR: u64 = 64 * 1024;

/// [`run_capped`] for a listing whose size the data decides (a recursive `ls-tree`, a `log
/// --name-only` over a worker's commits): git's stdout is read as it comes and counted, and git is
/// killed with its process group as soon as it goes past `bound` ([`Bounded::Over`]), so a tree
/// that reuses one subtree many times (a few KiB that list as billions of paths) costs neither
/// memory nor time.
///
/// # Errors
/// [`GitError`], among them [`GitError::TimedOut`] when `caps.time` passes.
pub async fn run_capped_bounded(
    cwd: Option<&Path>,
    args: &[&OsStr],
    caps: Caps,
    bound: Bound,
) -> Result<Bounded, GitError> {
    let line = capped_display(args);
    let spawn_error = |source| GitError::Spawn {
        command: line.clone(),
        source,
    };
    let mut command = capped(cwd, args, caps, &[])?;
    procgroup::isolate(&mut command);
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(spawn_error)?;
    let mut group = GroupKill::new(&child);
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let read = async move {
        let Some(mut stdout) = stdout else {
            return Ok(Some(Vec::new()));
        };
        let mut out = Vec::new();
        let mut records = 0usize;
        let mut chunk = [0u8; 8192];
        loop {
            let n = stdout.read(&mut chunk).await?;
            if n == 0 {
                return Ok::<_, std::io::Error>(Some(out));
            }
            let part = &chunk[..n];
            records = records.saturating_add(part.split(|b| *b == bound.separator).count() - 1);
            if records > bound.records || (out.len() + n) as u64 > bound.bytes {
                return Ok(None);
            }
            out.extend_from_slice(part);
        }
    };
    // Its own task: a git that is past its bound is blocked on stdout and never closes stderr, so
    // stderr must not hold up the kill.
    let drain = tokio::spawn(async move {
        let mut errors = Vec::new();
        if let Some(stderr) = stderr {
            let mut stderr = stderr;
            let _ = (&mut stderr)
                .take(MAX_STDERR)
                .read_to_end(&mut errors)
                .await;
            // The rest is read and dropped, so a chatty git never blocks on a full stderr.
            let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
        }
        errors
    });
    let Ok(read) = tokio::time::timeout(caps.time, read).await else {
        group.kill();
        if let Err(error) = child.kill().await {
            tracing::warn!(%error, command = %line, "could not kill a timed-out git");
        }
        drain.abort();
        return Err(GitError::TimedOut {
            command: line,
            limit: caps.time,
        });
    };
    let out = match read {
        Ok(Some(out)) => out,
        Ok(None) => {
            group.kill();
            if let Err(error) = child.kill().await {
                tracing::warn!(%error, command = %line, "could not kill a git past its bound");
            }
            drain.abort();
            return Ok(Bounded::Over);
        }
        Err(source) => {
            drain.abort();
            return Err(spawn_error(source));
        }
    };
    let status = child.wait().await.map_err(spawn_error)?;
    group.disarm();
    if status.success() {
        drain.abort();
        Ok(Bounded::Complete(out))
    } else {
        let errors = drain.await.unwrap_or_default();
        Err(GitError::Failed {
            command: line,
            status,
            stderr: String::from_utf8_lossy(&errors).trim().to_owned(),
        })
    }
}

/// [`run_capped`] for a caller that is not async: the same caps and the same `prlimit` wrapper, the
/// time cap held by polling the child and killing it past `caps.time` (git and the one or two
/// processes it starts; there is no process group). Returns git's stdout as it is.
///
/// For reads of Loom's own repository that run in a check (`RepoView`), which is synchronous.
///
/// # Errors
/// As [`run_capped`].
pub fn run_capped_blocking(
    cwd: Option<&Path>,
    args: &[&OsStr],
    caps: Caps,
) -> Result<Vec<u8>, GitError> {
    use std::io::Read;

    let line = capped_display(args);
    let spawn_error = |source| GitError::Spawn {
        command: line.clone(),
        source,
    };
    let mut child = blocking_command(cwd, args, caps)?
        .spawn()
        .map_err(spawn_error)?;
    let drain = |pipe: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut pipe) = pipe {
                // A failed read leaves what was read: the exit status says whether git succeeded.
                let _ = pipe.read_to_end(&mut bytes);
            }
            bytes
        })
    };
    let stdout = drain(
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let stderr = drain(
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
    );
    let deadline = std::time::Instant::now() + caps.time;
    let mut pause = Duration::from_millis(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() >= deadline => {
                if let Err(error) = child.kill() {
                    tracing::warn!(%error, command = %line, "could not kill a timed-out git");
                }
                // Reaps git; the readers end when its pipes close.
                let _ = child.wait();
                let _ = (stdout.join(), stderr.join());
                return Err(GitError::TimedOut {
                    command: line,
                    limit: caps.time,
                });
            }
            Ok(None) => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(20));
            }
            Err(source) => return Err(spawn_error(source)),
        }
    };
    let stdout = stdout.join().unwrap_or_default();
    let stderr = stderr.join().unwrap_or_default();
    if status.success() {
        Ok(stdout)
    } else {
        Err(GitError::Failed {
            command: line,
            status,
            stderr: String::from_utf8_lossy(&stderr).trim().to_owned(),
        })
    }
}

/// The blocking `git <args>` process under `caps`' data-memory cap (Linux: `prlimit --data`),
/// with stdin closed and stdout and stderr piped, not started; refused by the guard like every
/// other git ([`admit`]).
fn blocking_command(
    cwd: Option<&Path>,
    args: &[&OsStr],
    caps: Caps,
) -> Result<std::process::Command, GitError> {
    admit(cwd, args, &[], Guard::Checked)?;
    let mut command = if cfg!(target_os = "linux") {
        let mut command = std::process::Command::new("prlimit");
        command
            .arg(format!("--data={0}:{0}", caps.data_bytes))
            .arg("--")
            .arg("git");
        command
    } else {
        std::process::Command::new("git")
    };
    git_env::isolate(&mut command);
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(command)
}

/// [`run_capped_bounded`] for a caller that is not async (the synchronous `RepoView` of a
/// capture): git's stdout is read as it comes on a thread of its own and counted; past `bound`
/// the thread stops and git is killed ([`Bounded::Over`]), past `caps.time` too
/// ([`GitError::TimedOut`]).
///
/// # Errors
/// [`GitError`], among them [`GitError::TimedOut`] when `caps.time` passes.
pub fn run_capped_bounded_blocking(
    cwd: Option<&Path>,
    args: &[&OsStr],
    caps: Caps,
    bound: Bound,
) -> Result<Bounded, GitError> {
    use std::io::Read;

    let line = capped_display(args);
    let spawn_error = |source| GitError::Spawn {
        command: line.clone(),
        source,
    };
    let mut child = blocking_command(cwd, args, caps)?
        .spawn()
        .map_err(spawn_error)?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let reader = std::thread::spawn(move || -> std::io::Result<Option<Vec<u8>>> {
        let Some(mut stdout) = stdout else {
            return Ok(Some(Vec::new()));
        };
        let mut out = Vec::new();
        let mut records = 0usize;
        let mut chunk = [0u8; 8192];
        loop {
            let n = stdout.read(&mut chunk)?;
            if n == 0 {
                return Ok(Some(out));
            }
            let part = &chunk[..n];
            records = records.saturating_add(part.split(|b| *b == bound.separator).count() - 1);
            if records > bound.records || (out.len() + n) as u64 > bound.bytes {
                return Ok(None);
            }
            out.extend_from_slice(part);
        }
    });
    let errors = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        if let Some(stderr) = stderr {
            let mut stderr = stderr;
            let _ = (&mut stderr).take(MAX_STDERR).read_to_end(&mut bytes);
            // The rest is read and dropped, so a chatty git never blocks on a full stderr.
            let _ = std::io::copy(&mut stderr, &mut std::io::sink());
        }
        bytes
    });
    let deadline = std::time::Instant::now() + caps.time;
    let mut pause = Duration::from_millis(1);
    let kill = |child: &mut std::process::Child| {
        if let Err(error) = child.kill() {
            tracing::warn!(%error, command = %line, "could not kill a git");
        }
        let _ = child.wait();
    };
    while !reader.is_finished() {
        if std::time::Instant::now() >= deadline {
            kill(&mut child);
            return Err(GitError::TimedOut {
                command: line.clone(),
                limit: caps.time,
            });
        }
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_millis(20));
    }
    let out = match reader.join() {
        Ok(Ok(Some(out))) => out,
        Ok(Ok(None)) => {
            kill(&mut child);
            return Ok(Bounded::Over);
        }
        Ok(Err(source)) => {
            kill(&mut child);
            return Err(spawn_error(source));
        }
        Err(_) => {
            kill(&mut child);
            return Err(spawn_error(std::io::Error::other(
                "the reader of git's output panicked",
            )));
        }
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() >= deadline => {
                kill(&mut child);
                return Err(GitError::TimedOut {
                    command: line.clone(),
                    limit: caps.time,
                });
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            Err(source) => return Err(spawn_error(source)),
        }
    };
    let errors = errors.join().unwrap_or_default();
    if status.success() {
        Ok(Bounded::Complete(out))
    } else {
        Err(GitError::Failed {
            command: line.clone(),
            status,
            stderr: String::from_utf8_lossy(&errors).trim().to_owned(),
        })
    }
}

/// The command line of [`run_capped`] for messages: on Linux it names `prlimit`, so a host
/// without it is told what is missing.
fn capped_display(args: &[&OsStr]) -> String {
    if cfg!(target_os = "linux") {
        format!("prlimit -- {}", display(args))
    } else {
        display(args)
    }
}

/// The command [`run_capped`] runs: the `git <args>` process under `caps`' data-memory cap
/// (through `prlimit --data` on Linux; outside Linux only the caller's time cap holds), not
/// started, also for a caller that streams git's output itself. The caller holds the time cap;
/// the process is killed when its handle is dropped.
///
/// The guard has checked the working directory, the arguments and the environment it was given:
/// the caller must not give the returned command another working directory, more arguments or
/// more environment, which the guard would not see.
///
/// # Errors
/// [`GitError::WorkerClone`] when the guard refuses the command.
pub fn capped_command(
    cwd: Option<&Path>,
    args: &[&OsStr],
    caps: Caps,
) -> Result<Command, GitError> {
    capped(cwd, args, caps, &[])
}

/// [`capped_command`] with `env` added to git's environment.
#[cfg(target_os = "linux")]
fn capped(
    cwd: Option<&Path>,
    args: &[&OsStr],
    caps: Caps,
    env: Env<'_>,
) -> Result<Command, GitError> {
    let limit = format!("--data={0}:{0}", caps.data_bytes);
    let mut command = Command::new("prlimit");
    command.arg(limit).arg("--").arg("git");
    with_args(command, cwd, args, &[], env, Guard::Checked)
}

/// [`capped_command`] with `env` added to git's environment.
#[cfg(not(target_os = "linux"))]
fn capped(
    cwd: Option<&Path>,
    args: &[&OsStr],
    _caps: Caps,
    env: Env<'_>,
) -> Result<Command, GitError> {
    configured(cwd, args, &[], env, Guard::Checked)
}

/// The command [`run_network`] runs.
fn network_command(cwd: Option<&Path>, args: &[&OsStr], env: Env<'_>) -> Result<Command, GitError> {
    let mut command = configured(cwd, args, &NETWORK_CONFIG, env, Guard::Checked)?;
    procgroup::isolate(&mut command);
    Ok(command)
}

/// The `git <args>` process (in `cwd` when given), not started: the one entry for a caller that
/// streams git's input or output itself. Prompts for credentials are off, stdin is closed unless
/// the caller pipes it, and the process is killed when its handle is dropped.
///
/// The guard has checked the working directory, the arguments and the environment it was given:
/// the caller must not give the returned command another working directory, more arguments or
/// more environment, which the guard would not see.
///
/// # Errors
/// [`GitError::WorkerClone`] when the guard refuses the command.
pub fn command(cwd: Option<&Path>, args: &[&OsStr]) -> Result<Command, GitError> {
    configured(cwd, args, &[], &[], Guard::Checked)
}

/// Variables a caller hands git explicitly.
type Env<'a> = &'a [(&'a OsStr, &'a OsStr)];

/// How the guard checks a command: nothing under the runs root, or, for the clone of a run before
/// its worker starts ([`run_unstarted`]), nothing under it but that run's own directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Guard<'a> {
    Checked,
    Unstarted(&'a Path),
}

/// The guard every git passes before it is built (spec §10.7 point 2, H7): refuses a command that
/// names a path under a registered runs root ([`clone_guard`]).
fn admit(
    cwd: Option<&Path>,
    args: &[&OsStr],
    env: Env<'_>,
    guard: Guard<'_>,
) -> Result<(), GitError> {
    let allowed = match guard {
        Guard::Checked => None,
        Guard::Unstarted(run_dir) => Some(run_dir),
    };
    match clone_guard::check_git(cwd, args, env, allowed) {
        None => Ok(()),
        Some(path) => Err(GitError::WorkerClone {
            command: display(args),
            path: path.display().to_string(),
        }),
    }
}

/// `git -c <key=value>… <args>` in `cwd`, with prompts off and stdin closed. Errors show the
/// command without the `-c` pairs: [`display`] of `args`.
fn configured(
    cwd: Option<&Path>,
    args: &[&OsStr],
    config: &[(&str, &str)],
    env: Env<'_>,
    guard: Guard<'_>,
) -> Result<Command, GitError> {
    with_args(Command::new("git"), cwd, args, config, env, guard)
}

/// `command` (git, or a wrapper that `exec`s git) past the guard ([`admit`]), with the isolated
/// environment (`git_env`) plus `env`, the working directory, the `-c` pairs, `args`, prompts off
/// and stdin closed. Every async git is built here.
fn with_args(
    mut command: Command,
    cwd: Option<&Path>,
    args: &[&OsStr],
    config: &[(&str, &str)],
    env: Env<'_>,
    guard: Guard<'_>,
) -> Result<Command, GitError> {
    admit(cwd, args, env, guard)?;
    git_env::isolate(command.as_std_mut());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    for (key, value) in config {
        command.arg("-c").arg(format!("{key}={value}"));
    }
    command
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .kill_on_drop(true);
    Ok(command)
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
    command: Command,
    line: &str,
    limit: Option<Duration>,
) -> Result<Vec<u8>, GitError> {
    execute_with(command, line, limit, None).await
}

/// Runs `command`, writing `stdin` to it when given (the caller piped its stdin), and collects its
/// output within `limit`.
async fn execute_with(
    mut command: Command,
    line: &str,
    limit: Option<Duration>,
    stdin: Option<&[u8]>,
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
            if let Ok(output) = tokio::time::timeout(limit, collect(&mut child, stdin)).await {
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
        None => collect(&mut child, stdin).await,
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

/// Writes `stdin` to `child` (then closes it), reads all of its stdout and stderr and waits for it
/// to exit.
async fn collect(child: &mut Child, stdin: Option<&[u8]>) -> std::io::Result<Output> {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let pipe = child.stdin.take();
    let write = async move {
        if let (Some(mut pipe), Some(bytes)) = (pipe, stdin) {
            // A write that fails is git quitting early; its exit status says why.
            let _ = pipe.write_all(bytes).await;
        }
    };
    let ((), out, err, status) = tokio::join!(
        write,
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

    /// Runs `git config --get <key>` as a network call would, with config the caller passes
    /// through git's `GIT_CONFIG_*` variables.
    async fn get_with_explicit_config(cwd: &Path, key: &str) -> String {
        let args = ["config".as_ref(), "--get".as_ref(), OsStr::new(key)];
        let env: [(&OsStr, &OsStr); 3] = [
            ("GIT_CONFIG_COUNT".as_ref(), "1".as_ref()),
            ("GIT_CONFIG_KEY_0".as_ref(), "loom.inherited".as_ref()),
            ("GIT_CONFIG_VALUE_0".as_ref(), "kept".as_ref()),
        ];
        let command = network_command(Some(cwd), &args, &env).expect("built");
        let raw = execute(command, &display(&args), Some(Duration::from_secs(30)))
            .await
            .expect("git config runs");
        trimmed(&raw)
    }

    // Unix: on Windows a timed-out git's children are not killed (`procgroup`), so the alias's
    // `sleep` would hold the pipes open until it ends by itself.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_capped_call_past_its_time_is_killed() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let caps = Caps {
            time: Duration::from_secs(1),
            data_bytes: 1 << 30,
        };
        let args = [
            "-c".as_ref(),
            "alias.wait=!sleep 30".as_ref(),
            "wait".as_ref(),
        ];
        let ran = run_capped(Some(tmp.path()), &args, caps).await;
        assert!(matches!(ran, Err(GitError::TimedOut { .. })), "{ran:?}");
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_capped_call_runs_with_its_data_limit() {
        let caps = Caps {
            time: Duration::from_secs(30),
            data_bytes: 1 << 30,
        };
        let alias = "alias.limits=!grep 'Max data size' /proc/self/limits";
        let args = ["-c".as_ref(), OsStr::new(alias), "limits".as_ref()];
        let limits = run_capped(None, &args, caps).await.expect("git runs");
        let words: Vec<&str> = limits.split_whitespace().collect();
        assert_eq!(
            words.get(3..5),
            Some(&["1073741824", "1073741824"][..]),
            "{limits}"
        );
        // Below what git needs to start, it fails instead of running.
        let tiny = Caps {
            data_bytes: 64 * 1024,
            ..caps
        };
        let ran = run_capped(None, &["version".as_ref()], tiny).await;
        assert!(matches!(ran, Err(GitError::Failed { .. })), "{ran:?}");
        // A missing `prlimit` is named in the error.
        let args = ["version".as_ref()];
        let missing = Command::new("/nonexistent/prlimit");
        let error = execute(missing, &capped_display(&args), None)
            .await
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(
            error.starts_with("could not start `prlimit -- git version`"),
            "{error}"
        );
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
    async fn a_network_call_keeps_config_a_caller_passes() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let inherited = get_with_explicit_config(tmp.path(), "loom.inherited").await;
        let speed = get_with_explicit_config(tmp.path(), "http.lowSpeedLimit").await;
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
        (
            network_command(Some(cwd), &args, &[]).expect("built"),
            display(&args),
        )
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

    #[tokio::test]
    async fn a_capped_call_gets_its_stdin_and_its_variables() {
        let caps = Caps {
            time: Duration::from_secs(30),
            data_bytes: 1 << 30,
        };
        let hashed = run_capped_with(
            None,
            &["hash-object".as_ref(), "--stdin".as_ref()],
            Input {
                env: &[],
                stdin: Some(
                    b"hello
",
                ),
            },
            caps,
        )
        .await
        .expect("hash-object runs");
        assert_eq!(trimmed(&hashed), "ce013625030ba8dba906f756967f9e9ca394464a");
        let name = OsStr::new("Someone Else");
        let ident = run_capped_with(
            None,
            &["var".as_ref(), "GIT_AUTHOR_IDENT".as_ref()],
            Input {
                env: &[
                    ("GIT_AUTHOR_NAME", name),
                    ("GIT_AUTHOR_EMAIL", OsStr::new("else@example.test")),
                ],
                stdin: None,
            },
            caps,
        )
        .await
        .expect("git var runs");
        assert!(
            trimmed(&ident).starts_with("Someone Else <else@example.test>"),
            "{}",
            trimmed(&ident)
        );
    }

    #[tokio::test]
    async fn a_bounded_call_is_cut_off_past_its_records_or_its_bytes() {
        let caps = Caps {
            time: Duration::from_secs(30),
            data_bytes: 1 << 30,
        };
        // `git var -l` prints many lines; `git version` one.
        let bound = |records, bytes| Bound {
            records,
            bytes,
            separator: b'\n',
        };
        let many = run_capped_bounded(
            None,
            &["var".as_ref(), "-l".as_ref()],
            caps,
            bound(1, 1 << 20),
        )
        .await
        .expect("git var runs");
        assert_eq!(many, Bounded::Over);
        let few_bytes = run_capped_bounded(None, &["version".as_ref()], caps, bound(10, 3))
            .await
            .expect("git version runs");
        assert_eq!(few_bytes, Bounded::Over);
        let whole = run_capped_bounded(None, &["version".as_ref()], caps, bound(10, 1 << 20))
            .await
            .expect("git version runs");
        assert!(
            matches!(&whole, Bounded::Complete(out) if out.starts_with(b"git version")),
            "{whole:?}"
        );
        let failed = run_capped_bounded(
            None,
            &["no-such-command".as_ref()],
            caps,
            bound(10, 1 << 20),
        )
        .await;
        assert!(matches!(failed, Err(GitError::Failed { .. })), "{failed:?}");
    }

    #[test]
    fn a_blocking_bounded_call_is_cut_off_past_its_records_or_its_bytes() {
        let caps = Caps {
            time: Duration::from_secs(30),
            data_bytes: 1 << 30,
        };
        let bound = |records, bytes| Bound {
            records,
            bytes,
            separator: b'\n',
        };
        let many = run_capped_bounded_blocking(
            None,
            &["var".as_ref(), "-l".as_ref()],
            caps,
            bound(1, 1 << 20),
        )
        .expect("git var runs");
        assert_eq!(many, Bounded::Over);
        let whole =
            run_capped_bounded_blocking(None, &["version".as_ref()], caps, bound(10, 1 << 20))
                .expect("git version runs");
        assert!(
            matches!(&whole, Bounded::Complete(out) if out.starts_with(b"git version")),
            "{whole:?}"
        );
        let failed = run_capped_bounded_blocking(
            None,
            &["no-such-command".as_ref()],
            caps,
            bound(10, 1 << 20),
        );
        assert!(matches!(failed, Err(GitError::Failed { .. })), "{failed:?}");
    }
}
