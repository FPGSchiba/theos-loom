//! `.loom/weakening/` (`docs/repo-contract.md` §1.3): ast-grep rule files and `loom.toml`.
//!
//! The rule files are kept as text here; the weakening engine parses them as ast-grep rules.

use std::path::Path;

use serde::Deserialize;

use super::{check_format, parse_toml, read_text};
use crate::repo::Checkout;
use crate::{ConfigError, GateError};

/// The folder, repo-relative.
pub const WEAKENING_DIR: &str = ".loom/weakening";
/// The optional settings file in it.
pub const LOOM_TOML_FILE: &str = ".loom/weakening/loom.toml";

/// Which way a threshold's value is weaker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weaker {
    /// A lower value is weaker (a coverage floor).
    Lower,
    /// A higher value is weaker (a size limit).
    Higher,
}

/// A threshold that must not move the weaker way.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Threshold {
    /// The file with the value: TOML, JSON or YAML, by extension.
    pub file: String,
    /// An RFC 6901 JSON Pointer into the parsed file.
    pub pointer: String,
    /// Which way is weaker.
    pub weaker: Weaker,
}

/// `.loom/weakening/loom.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoomToml {
    format: Option<u32>,
    /// Ids of Loom's built-in rules this repo turns off.
    #[serde(default)]
    pub disable: Vec<String>,
    /// The thresholds.
    #[serde(default)]
    pub threshold: Vec<Threshold>,
}

impl LoomToml {
    /// Parses the text of `.loom/weakening/loom.toml`.
    ///
    /// # Errors
    /// [`ConfigError`] naming the file and the key that is unknown or wrong.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let parsed: Self = parse_toml(LOOM_TOML_FILE, text)?;
        if parsed.format.is_none() {
            return Err(ConfigError::Invalid {
                file: LOOM_TOML_FILE.to_owned(),
                key: "format".to_owned(),
                message: "is required (`format = 1`)".to_owned(),
            });
        }
        check_format(LOOM_TOML_FILE, parsed.format)?;
        Ok(parsed)
    }
}

/// An ast-grep rule file as the repo has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleFile {
    /// The repo-relative path.
    pub path: String,
    /// The YAML text, one or more rules.
    pub text: String,
}

/// The repo's weakening configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WeakeningConfig {
    /// The `*.yml` and `*.yaml` files directly in the folder, by path.
    pub rules: Vec<RuleFile>,
    /// `loom.toml`, or its defaults when there is none.
    pub loom: LoomToml,
}

impl WeakeningConfig {
    /// Reads the folder at `commit`. A commit without the folder gives the empty configuration.
    pub(crate) async fn read(
        checkout: &Checkout,
        commit: &str,
    ) -> Result<Result<Self, ConfigError>, GateError> {
        let prefix = format!("{WEAKENING_DIR}/");
        let mut paths: Vec<String> = checkout
            .files(commit)
            .await?
            .into_iter()
            .filter(|p| {
                p.strip_prefix(&prefix).is_some_and(|n| {
                    !n.contains('/')
                        && Path::new(n)
                            .extension()
                            .is_some_and(|e| e == "yml" || e == "yaml")
                })
            })
            .collect();
        paths.sort();
        let mut rules = Vec::new();
        for path in paths {
            match read_text(checkout, commit, &path).await? {
                Ok(text) => rules.push(RuleFile { path, text }),
                Err(error) => return Ok(Err(error)),
            }
        }
        let loom = match checkout.blob_id(commit, LOOM_TOML_FILE).await? {
            None => LoomToml::default(),
            Some(_) => match read_text(checkout, commit, LOOM_TOML_FILE).await? {
                Ok(text) => match LoomToml::parse(&text) {
                    Ok(loom) => loom,
                    Err(error) => return Ok(Err(error)),
                },
                Err(error) => return Ok(Err(error)),
            },
        };
        Ok(Ok(Self { rules, loom }))
    }
}
