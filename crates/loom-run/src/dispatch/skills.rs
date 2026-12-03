//! The skills log: JSON lines under the work tree's git directory, never committed.
//!
//! The implementer's `PreToolUse` hook records here that the worker loaded the kit's skill
//! `subagent-driven-development`; until then it denies every subagent start (decision 0040).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use loom_core::kit::Role;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::log::git_dir;

/// The kit skill whose load opens the gate on subagent starts.
pub const SDD_SKILL: &str = "subagent-driven-development";

/// One skill load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillEntry {
    /// The role of the worker that loaded the skill.
    pub role: Role,
    /// The skill's bare name.
    pub skill: String,
    /// When the hook saw it, as an RFC 3339 time (UTC).
    pub at: String,
}

impl SkillEntry {
    /// An entry stamped with the current time.
    ///
    /// # Errors
    ///
    /// When the time cannot be formatted.
    pub fn now(role: Role, skill: &str) -> io::Result<Self> {
        let at = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .map_err(io::Error::other)?;
        Ok(Self {
            role,
            skill: skill.to_owned(),
            at,
        })
    }
}

/// Whether `skill`, however the model wrote it (whitespace, a leading `/`, a `plugin:` prefix),
/// is the kit's `subagent-driven-development`: bare or as `loom-kit:subagent-driven-development`.
#[must_use]
pub fn is_sdd(skill: &str) -> bool {
    let skill = skill.trim().trim_start_matches('/').trim();
    match skill.rsplit_once(':') {
        Some((plugin, name)) => plugin.trim() == "loom-kit" && name.trim() == SDD_SKILL,
        None => skill == SDD_SKILL,
    }
}

/// `<git dir>/loom/skills.jsonl` of the work tree `work`.
fn path(work: &Path) -> io::Result<PathBuf> {
    Ok(git_dir(work)?.join("loom").join("skills.jsonl"))
}

/// Appends `entry` to the log, creating the log and its directory on the first call.
///
/// # Errors
///
/// When git cannot name the git directory or the log cannot be written.
pub fn record(work: &Path, entry: &SkillEntry) -> io::Result<()> {
    let path = path(work)?;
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

/// Whether the log holds a load of the kit's `subagent-driven-development` by `role`; a missing
/// log holds none.
///
/// # Errors
///
/// When git cannot name the git directory, or the log cannot be read or holds a bad line.
pub fn sdd_loaded(work: &Path, role: Role) -> io::Result<bool> {
    let text = match fs::read_to_string(path(work)?) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let entry: SkillEntry = serde_json::from_str(line).map_err(io::Error::other)?;
        if entry.role == role && entry.skill == SDD_SKILL {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::is_sdd;

    #[test]
    fn the_kit_skill_is_recognised_in_every_written_form() {
        for ok in [
            "subagent-driven-development",
            "loom-kit:subagent-driven-development",
            " /loom-kit:subagent-driven-development ",
        ] {
            assert!(is_sdd(ok), "{ok}");
        }
        for no in [
            "superpowers:subagent-driven-development",
            "loom-kit:brainstorming",
            "subagent-driven-development-x",
            "",
        ] {
            assert!(!is_sdd(no), "{no}");
        }
    }
}
