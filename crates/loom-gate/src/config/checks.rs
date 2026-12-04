//! `.loom/checks.toml` (`docs/repo-contract.md` §1.1).

use serde::Deserialize;

use super::{check_format, parse_toml};
use crate::ConfigError;

/// The file, repo-relative.
pub const CHECKS_FILE: &str = ".loom/checks.toml";

/// What a declared check is for, besides being required.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckRole {
    /// It scans for secrets (R10).
    Secrets,
    /// It runs the code on a software renderer (R12).
    SoftwareRenderer,
}

/// A `[[check]]`: a CI job and required status check.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredCheck {
    /// The job's and the status check's name.
    pub name: String,
    /// The command that runs it locally.
    pub command: String,
    /// A free list that Loom doesn't read.
    #[serde(default)]
    pub parts: Vec<String>,
    /// What the check is for.
    #[serde(default)]
    pub roles: Vec<CheckRole>,
}

/// A `[[scheduled]]` entry: hardware-bound tests outside the required checks.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScheduledCheck {
    /// The entry's name.
    pub name: String,
    /// The command that runs it.
    pub command: String,
    /// The hardware it needs, such as `gpu`.
    pub hardware: String,
}

/// The parsed `.loom/checks.toml`. Parsing is the format only; unique names and the like are
/// the rules'.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChecksToml {
    format: Option<u32>,
    /// The `[[check]]` entries, in file order.
    #[serde(default)]
    pub check: Vec<DeclaredCheck>,
    /// The `[[scheduled]]` entries, in file order.
    #[serde(default)]
    pub scheduled: Vec<ScheduledCheck>,
}

impl ChecksToml {
    /// Parses the text of `.loom/checks.toml`.
    ///
    /// # Errors
    /// [`ConfigError`] naming the file and the key that is unknown or wrong.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let parsed: Self = parse_toml(CHECKS_FILE, text)?;
        check_format(CHECKS_FILE, parsed.format)?;
        Ok(parsed)
    }
}
