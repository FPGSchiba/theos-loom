//! The `.loom/` files of a component repo (`docs/repo-contract.md` §1).
//!
//! All are TOML (or ast-grep YAML) read from one commit through git, parsed strictly: an unknown
//! key is an error that names the file and the key.

mod checks;
mod protected;
mod weakening;

use serde::de::DeserializeOwned;

use crate::repo::Checkout;
use crate::{ConfigError, GateError};

pub use checks::{CHECKS_FILE, CheckRole, ChecksToml, DeclaredCheck, ScheduledCheck};
pub use protected::{PROTECTED_FILE, ProtectedToml, TableRule};
pub use weakening::{
    LOOM_TOML_FILE, LoomToml, RuleFile, Threshold, WEAKENING_DIR, WeakeningConfig, Weaker,
};

/// The only format version there is; an absent `format` means it.
const FORMAT: u32 = 1;

/// The `.loom/` files of one commit, each read on its own: a file that is missing or bad fails
/// only the rule that reads it.
#[derive(Debug)]
pub struct LoomFiles {
    /// `.loom/checks.toml`.
    pub checks: Result<ChecksToml, ConfigError>,
    /// `.loom/protected.toml`.
    pub protected: Result<ProtectedToml, ConfigError>,
    /// `.loom/weakening/`; no folder is an empty configuration.
    pub weakening: Result<WeakeningConfig, ConfigError>,
}

/// Reads the `.loom/` files of `commit`.
///
/// # Errors
/// [`GateError`] when git fails; a file that is missing or doesn't parse is in the result.
pub async fn read_loom_files(checkout: &Checkout, commit: &str) -> Result<LoomFiles, GateError> {
    let checks = match read_text(checkout, commit, CHECKS_FILE).await? {
        Ok(text) => ChecksToml::parse(&text),
        Err(error) => Err(error),
    };
    let protected = match read_text(checkout, commit, PROTECTED_FILE).await? {
        Ok(text) => ProtectedToml::parse(&text),
        Err(error) => Err(error),
    };
    let weakening = WeakeningConfig::read(checkout, commit).await?;
    Ok(LoomFiles {
        checks,
        protected,
        weakening,
    })
}

/// The text of `file` in `commit`: `Missing` when absent, `NotText` when not UTF-8.
pub(crate) async fn read_text(
    checkout: &Checkout,
    commit: &str,
    file: &str,
) -> Result<Result<String, ConfigError>, GateError> {
    Ok(match checkout.read(commit, file).await? {
        None => Err(ConfigError::Missing {
            file: file.to_owned(),
        }),
        Some(bytes) => String::from_utf8(bytes).map_err(|_| ConfigError::NotText {
            file: file.to_owned(),
        }),
    })
}

/// Parses `text` as the TOML of `file`, strictly.
pub(crate) fn parse_toml<T: DeserializeOwned>(file: &str, text: &str) -> Result<T, ConfigError> {
    toml::from_str(text).map_err(|error| ConfigError::toml(file, text, &error))
}

/// Refuses a `format` other than 1.
pub(crate) fn check_format(file: &str, format: Option<u32>) -> Result<(), ConfigError> {
    match format {
        None | Some(FORMAT) => Ok(()),
        Some(other) => Err(ConfigError::Invalid {
            file: file.to_owned(),
            key: "format".to_owned(),
            message: format!("is {other}, the only format is {FORMAT}"),
        }),
    }
}
