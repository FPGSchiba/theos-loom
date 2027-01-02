//! The builder-check answers (spec R-k): what the refiner's fresh-subagent check of a design
//! said, as the `post-tool-use` hook saw it, in the dispatch log next to the starts.
//!
//! A start line is an [`Entry`](super::Entry); an answer line carries an `answer` field, which
//! [`super::read`] skips. The decider reads the latest answer from the run's clone.

use std::io;
use std::path::Path;

use loom_core::kit::Role;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::Template;
use super::log::{append_line, read_lines};

/// The final answer of one subagent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerEntry {
    /// The role of the worker that started the subagent.
    pub role: Role,
    /// The template its prompt was built from.
    pub template: Template,
    /// The subagent's final answer, as text.
    pub answer: String,
    /// When the hook saw it, as an RFC 3339 time (UTC).
    pub at: String,
}

impl AnswerEntry {
    /// An entry stamped with the current time.
    ///
    /// # Errors
    ///
    /// When the time cannot be formatted.
    pub fn now(role: Role, template: Template, answer: String) -> io::Result<Self> {
        let at = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .map_err(io::Error::other)?;
        Ok(Self {
            role,
            template,
            answer,
            at,
        })
    }
}

/// Appends `entry` to the dispatch log of the work tree `work`.
///
/// # Errors
///
/// When git cannot name the git directory or the log cannot be written.
pub fn record(work: &Path, entry: &AnswerEntry) -> io::Result<()> {
    append_line(work, entry)
}

/// The answer of the last builder check, or `None` when there is none.
///
/// # Errors
///
/// When git cannot name the git directory, or the log cannot be read or holds a bad line.
pub fn latest_builder_check(work: &Path) -> io::Result<Option<String>> {
    latest_in(read_lines(work)?)
}

/// The answer of the last builder check in the dispatch log file at `log` (`None` when there is
/// none or no such file). The `loom kit decider` shim reads it through this: it is told paths and
/// needs no git.
///
/// # Errors
///
/// When the log is not a regular file or too long, cannot be read or holds a bad line.
pub fn latest_builder_check_at(log: &Path) -> io::Result<Option<String>> {
    latest_in(crate::jsonl::read(log)?)
}

fn latest_in(lines: Vec<serde_json::Value>) -> io::Result<Option<String>> {
    let mut latest = None;
    for line in lines {
        if line.get("answer").is_none() {
            continue;
        }
        let entry: AnswerEntry = serde_json::from_value(line).map_err(io::Error::other)?;
        if entry.template == Template::BuilderCheck {
            latest = Some(entry.answer);
        }
    }
    Ok(latest)
}
