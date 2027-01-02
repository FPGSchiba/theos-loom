//! The ask-decider log (spec R-l): `<git dir>/loom/ask-decider.jsonl` of a run's clone, never
//! committed. The `loom kit decider` shim appends every call with its reply or error; the
//! refiner check counts the answered questions. Writer and reader share [`LogEntry`].

use std::io;
use std::path::{Path, PathBuf};

use loom_core::kit::{AskDecider, AskKind, DeciderReply};
use serde::{Deserialize, Serialize};

use crate::dispatch::git_dir;
use crate::jsonl;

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
    /// The sha-256 (hex) of the document bytes the shim sent with an approval call. Inside the
    /// container the stop hook's check compares it with the document at `HEAD`; on the host the
    /// hash Loom computed itself in `decider_calls` is the one that counts (spec 10.5).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_sha256: Option<String>,
}

impl LogEntry {
    /// A call the decider replied to.
    #[must_use]
    pub fn replied(ask: AskDecider, reply: DeciderReply) -> Self {
        Self {
            ask,
            reply: Some(reply),
            error: None,
            document_sha256: None,
        }
    }

    /// A call that failed with `error`.
    #[must_use]
    pub fn failed(ask: AskDecider, error: String) -> Self {
        Self {
            ask,
            reply: None,
            error: Some(error),
            document_sha256: None,
        }
    }

    /// This entry with the sha-256 of the document the call carried.
    #[must_use]
    pub fn with_document_sha256(mut self, sha256: String) -> Self {
        self.document_sha256 = Some(sha256);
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
    jsonl::append(path, entry)
}

/// Reads the log in order; a missing log is empty. The log is the worker's: only a regular file
/// of at most [`jsonl::MAX_BYTES`] is read.
///
/// # Errors
///
/// When git cannot name the git directory, the log is not a regular file or too long, or it
/// cannot be read or holds a bad line.
pub fn read(work: &Path) -> io::Result<Vec<LogEntry>> {
    jsonl::read(&log_path(work)?)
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
