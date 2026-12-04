//! The dispatch log: JSON lines under the work tree's git directory, never committed.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use loom_core::kit::Role;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::Template;

/// One subagent start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The role of the worker that started the subagent.
    pub role: Role,
    /// The template its prompt was built from.
    pub template: Template,
    /// Whether the hook let the start through.
    pub allowed: bool,
    /// When the hook saw it, as an RFC 3339 time (UTC).
    pub at: String,
}

impl Entry {
    /// An entry stamped with the current time.
    ///
    /// # Errors
    ///
    /// When the time cannot be formatted.
    pub fn now(role: Role, template: Template, allowed: bool) -> io::Result<Self> {
        let at = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .map_err(io::Error::other)?;
        Ok(Self {
            role,
            template,
            allowed,
            at,
        })
    }
}

/// The real git directory of the work tree `work`, as an absolute-or-`work`-joined path.
///
/// `<work>/.git` is a file in a linked worktree, so the real git directory comes from git (T5).
///
/// # Errors
///
/// When git does not run or `work` is not in a git work tree.
pub(crate) fn git_dir(work: &Path) -> io::Result<PathBuf> {
    let out = Command::new("git")
        .arg("-C")
        .arg(work)
        .args(["rev-parse", "--git-dir"])
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "git rev-parse --git-dir in {}: {}",
            work.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    Ok(work.join(dir))
}

/// The top level of the work tree that holds `dir` (`git rev-parse --show-toplevel`).
///
/// # Errors
///
/// When git does not run or `dir` is not in a git work tree.
pub(crate) fn top_level(dir: &Path) -> io::Result<PathBuf> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["rev-parse", "--show-toplevel"])
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!(
            "git rev-parse --show-toplevel in {}: {}",
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
}

/// `<git dir>/loom/dispatches.jsonl` of the work tree `work`.
fn log_path(work: &Path) -> io::Result<PathBuf> {
    Ok(git_dir(work)?.join("loom").join("dispatches.jsonl"))
}

/// Appends one JSON line to the log, creating the log and its directory on the first call.
pub(super) fn append_line(work: &Path, line: &impl Serialize) -> io::Result<()> {
    let path = log_path(work)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut line = serde_json::to_string(line).map_err(io::Error::other)?;
    line.push('\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}

/// Every line of the log as JSON, in order; a missing log is empty.
pub(super) fn read_lines(work: &Path) -> io::Result<Vec<serde_json::Value>> {
    let text = match fs::read_to_string(log_path(work)?) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| serde_json::from_str(line).map_err(io::Error::other))
        .collect()
}

/// Appends `entry` to the log, creating the log and its directory on the first call.
///
/// # Errors
///
/// When git cannot name the git directory or the log cannot be written.
pub fn append(work: &Path, entry: &Entry) -> io::Result<()> {
    append_line(work, entry)
}

/// Reads the subagent starts of the log in order; a missing log is empty. The recorded answers
/// of subagents ([`super::answers`]) share the file and are skipped.
///
/// # Errors
///
/// When git cannot name the git directory, or the log cannot be read or holds a bad line.
pub fn read(work: &Path) -> io::Result<Vec<Entry>> {
    read_lines(work)?
        .into_iter()
        .filter(|line| line.get("answer").is_none())
        .map(|line| serde_json::from_value(line).map_err(io::Error::other))
        .collect()
}
