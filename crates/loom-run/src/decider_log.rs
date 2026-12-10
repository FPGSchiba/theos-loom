//! The ask-decider log (spec R-l): `<git dir>/loom/ask-decider.jsonl` of a run's clone, never
//! committed. The `loom kit decider` shim appends every call with its reply or error; the
//! refiner check counts the answered questions. Writer and reader share [`LogEntry`].

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use loom_core::kit::{AskDecider, AskKind, DeciderReply};
use serde::{Deserialize, Serialize};

use crate::dispatch::git_dir;

/// One `ask_decider` call: what was asked and what came back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    /// The worker's call.
    pub ask: AskDecider,
    /// The decider's reply; `None` when the call failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<DeciderReply>,
    /// Why the call failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The clone's `HEAD` when the call came; empty when the shim could not tell. An approval
    /// holds only while its document did not change since this commit (spec R-v).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub head: String,
}

impl LogEntry {
    /// A call the decider replied to.
    #[must_use]
    pub fn replied(ask: AskDecider, reply: DeciderReply) -> Self {
        Self {
            ask,
            reply: Some(reply),
            error: None,
            head: String::new(),
        }
    }

    /// A call that failed with `error`.
    #[must_use]
    pub fn failed(ask: AskDecider, error: String) -> Self {
        Self {
            ask,
            reply: None,
            error: Some(error),
            head: String::new(),
        }
    }

    /// This entry with the clone's `HEAD` at the time of the call.
    #[must_use]
    pub fn with_head(mut self, head: String) -> Self {
        self.head = head;
        self
    }

    /// Whether this is a question that got a reply (not an approval request, not a failure).
    #[must_use]
    pub fn is_answered_question(&self) -> bool {
        self.ask.kind == AskKind::Question && self.reply.is_some()
    }
}

/// `<git dir>/loom/ask-decider.jsonl` of the work tree `work`.
fn log_path(work: &Path) -> io::Result<PathBuf> {
    Ok(git_dir(work)?.join("loom").join("ask-decider.jsonl"))
}

/// Appends `entry` to the log of the work tree `work`, creating the log and its directory on the
/// first call.
///
/// # Errors
///
/// When git cannot name the git directory or the log cannot be written.
pub fn append(work: &Path, entry: &LogEntry) -> io::Result<()> {
    append_to(&log_path(work)?, entry)
}

/// Appends `entry` to the log at `path`, creating it and its directory on the first call. The
/// shim `loom kit decider --log <path>` writes through this: it is told the path and needs no git.
///
/// # Errors
///
/// When the log cannot be written.
pub fn append_to(path: &Path, entry: &LogEntry) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut line = serde_json::to_string(entry).map_err(io::Error::other)?;
    line.push('\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(line.as_bytes())
}

/// Reads the log in order; a missing log is empty.
///
/// # Errors
///
/// When git cannot name the git directory, or the log cannot be read or holds a bad line.
pub fn read(work: &Path) -> io::Result<Vec<LogEntry>> {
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

/// How many questions the decider answered in the run of `work`.
///
/// # Errors
///
/// As [`read`].
pub fn answered(work: &Path) -> io::Result<usize> {
    Ok(read(work)?
        .iter()
        .filter(|entry| entry.is_answered_question())
        .count())
}
