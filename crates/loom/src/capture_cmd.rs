//! `loom kit capture`: turns the worker's clone (the current directory) into data, inside the
//! sandbox (decision 0058).
//!
//! It writes a git bundle holding the clone's `HEAD` (`refs/loom/head`) and a snapshot commit of
//! its work tree (`refs/loom/snapshot`, parent `HEAD`), copies of the kit's logs, and
//! `capture.json`. Git runs here, where the worker's own configuration affects only itself; the
//! clone's index, `HEAD` and branches stay as they are.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail};
use loom_core::run::RunId;
use loom_run::capture::LOGS;
use loom_run::capture::manifest::{FORMAT, LogEntry, LogState, Manifest};
use loom_run::jsonl::{self, Capped};

use crate::plan_cmd::{OK, UNREADABLE};

/// The ref of the clone's `HEAD` in the bundle.
const HEAD_REF: &str = "refs/loom/head";
/// The ref of the work tree's snapshot in the bundle.
const SNAPSHOT_REF: &str = "refs/loom/snapshot";

/// What `loom kit capture` was asked to do.
#[derive(Debug)]
pub struct CaptureArgs {
    /// The folder to write into.
    pub out: PathBuf,
    /// The bundle's prerequisite.
    pub base: String,
    /// The branch `HEAD` must be on.
    pub branch: String,
    /// The run, for the manifest.
    pub run: RunId,
    /// The cap on each log copied.
    pub max_log_bytes: u64,
}

/// Captures the clone in the current directory; exit 0 on success, 2 with the reason on `err`.
///
/// # Errors
/// Fails only when `out` or `err` cannot be written.
pub fn run(args: &CaptureArgs, out: &mut impl Write, err: &mut impl Write) -> Result<u8> {
    match capture(args, Path::new(".")) {
        Ok(manifest) => {
            writeln!(out, "{}", manifest.snapshot)?;
            Ok(OK)
        }
        Err(e) => {
            writeln!(err, "loom: capture: {e:#}")?;
            Ok(UNREADABLE)
        }
    }
}

/// Runs git in `clone` with `envs` and returns trimmed stdout.
fn git(clone: &Path, envs: &[(&str, &Path)], args: &[&str]) -> Result<String> {
    let mut command = Command::new("git");
    command
        .current_dir(clone)
        .args(["-c", "commit.gpgsign=false"])
        .args(args);
    for (key, value) in envs {
        command.env(key, value);
    }
    let output = command
        .output()
        .with_context(|| format!("cannot start git in {}", clone.display()))?;
    if !output.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// Makes the capture of the clone at `clone`.
fn capture(args: &CaptureArgs, clone: &Path) -> Result<Manifest> {
    let branch =
        git(clone, &[], &["symbolic-ref", "--short", "HEAD"]).context("HEAD is not on a branch")?;
    if branch != args.branch {
        bail!("HEAD is on `{branch}`, not on `{}`", args.branch);
    }
    let head = git(clone, &[], &["rev-parse", "--verify", "HEAD^{commit}"])?;
    let base = git(
        clone,
        &[],
        &[
            "rev-parse",
            "--verify",
            // `--base` comes from the command line: a value starting with `-` is a rev, never an
            // option.
            "--end-of-options",
            &format!("{}^{{commit}}", args.base),
        ],
    )
    .context("the base commit is not in the clone")?;
    let ancestor = Command::new("git")
        .current_dir(clone)
        .args(["merge-base", "--is-ancestor", &base, &head])
        .status()
        .context("cannot start git")?;
    if !ancestor.success() {
        bail!("the base {base} is not an ancestor of HEAD {head}");
    }
    let git_dir = PathBuf::from(git(clone, &[], &["rev-parse", "--absolute-git-dir"])?);

    let snapshot = snapshot(clone, &git_dir, &head)?;
    git(clone, &[], &["update-ref", SNAPSHOT_REF, &snapshot])?;
    git(clone, &[], &["update-ref", HEAD_REF, &head])?;

    fs::create_dir_all(args.out.join("logs"))?;
    let bundle = args.out.join("run.bundle");
    let bundle = bundle.to_string_lossy();
    git(
        clone,
        &[],
        &[
            "bundle",
            "create",
            &bundle,
            &format!("{base}..{HEAD_REF}"),
            SNAPSHOT_REF,
        ],
    )?;

    let logs = copy_logs(
        &git_dir.join("loom"),
        &args.out.join("logs"),
        args.max_log_bytes,
    )?;
    let manifest = Manifest {
        format: FORMAT,
        run: args.run,
        base,
        head,
        snapshot,
        logs,
    };
    fs::write(
        args.out.join("capture.json"),
        serde_json::to_vec_pretty(&manifest)?,
    )?;
    Ok(manifest)
}

/// A commit of the work tree on top of `head`, made with a copy of the clone's index so the real
/// one is left alone.
fn snapshot(clone: &Path, git_dir: &Path, head: &str) -> Result<String> {
    let index = git_dir.join("loom-capture-index");
    let result = snapshot_with(clone, git_dir, &index, head);
    // Best effort: the copy is only a temporary file.
    let _ = fs::remove_file(&index);
    result
}

fn snapshot_with(clone: &Path, git_dir: &Path, index: &Path, head: &str) -> Result<String> {
    let real = git_dir.join("index");
    if real.is_file() {
        fs::copy(&real, index).context("cannot copy the index")?;
    }
    let envs = [("GIT_INDEX_FILE", index)];
    git(clone, &envs, &["add", "-A"])?;
    let tree = git(clone, &envs, &["write-tree"])?;
    let ident = Path::new("loom");
    let commit = git(
        clone,
        &[
            ("GIT_AUTHOR_NAME", ident),
            ("GIT_AUTHOR_EMAIL", Path::new("loom@localhost")),
            ("GIT_COMMITTER_NAME", ident),
            ("GIT_COMMITTER_EMAIL", Path::new("loom@localhost")),
        ],
        &[
            "commit-tree",
            &tree,
            "-p",
            head,
            "-m",
            "loom: snapshot of the work tree",
        ],
    )?;
    Ok(commit)
}

/// Copies each of [`LOGS`] from `from` to `to`; only a regular file is copied.
fn copy_logs(from: &Path, to: &Path, cap: u64) -> Result<Vec<LogEntry>> {
    // A symlinked `.git/loom` is followed here, inside the sandbox only; the host's reader applies
    // its own no-link rules (H3).
    let mut entries = Vec::new();
    for name in LOGS {
        let state = match jsonl::read_capped(&from.join(name), cap) {
            Ok(Some(Capped::Whole(bytes))) => {
                fs::write(to.join(name), bytes)?;
                LogState::Present
            }
            Ok(Some(Capped::Cut(bytes))) => {
                fs::write(to.join(name), bytes)?;
                LogState::Cut
            }
            // Missing, or not a regular file: nothing is copied and nothing is followed.
            Ok(None) => LogState::Absent,
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => LogState::Absent,
            Err(e) => return Err(e).with_context(|| format!("cannot copy the log {name}")),
        };
        entries.push(LogEntry {
            name: name.to_owned(),
            state,
        });
    }
    Ok(entries)
}
