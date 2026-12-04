//! `.loom/protected.toml` (`docs/repo-contract.md` §1.2).
//!
//! Globs are read by `globset` with `literal_separator(true)`, as the gate of theos-loom reads
//! them: `*` stays inside a folder, `**` crosses folders. `protected` ignores case, `except`
//! does not.

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::Deserialize;

use super::{check_format, parse_toml};
use crate::repo::Checkout;
use crate::{ConfigError, GateError};

/// The file, repo-relative.
pub const PROTECTED_FILE: &str = ".loom/protected.toml";

/// A table inside a file that is protected on its own.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TableRule {
    /// The file, repo-relative with `/`, such as `Cargo.toml`.
    pub file: String,
    /// The dotted path of the table, such as `workspace.lints`.
    pub table: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    format: Option<u32>,
    protected: Vec<String>,
    #[serde(default)]
    except: Vec<String>,
    #[serde(default)]
    tables: Vec<TableRule>,
}

/// The paths and tables whose change waits for Jann.
#[derive(Debug, Clone)]
pub struct ProtectedToml {
    protected_patterns: Vec<String>,
    protected: GlobSet,
    except: GlobSet,
    tables: Vec<TableRule>,
}

impl ProtectedToml {
    /// Parses the text of `.loom/protected.toml`.
    ///
    /// # Errors
    /// [`ConfigError`] naming the file and the key that is unknown, wrong or not a glob.
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let raw: Raw = parse_toml(PROTECTED_FILE, text)?;
        check_format(PROTECTED_FILE, raw.format)?;
        Ok(Self {
            protected: glob_set("protected", &raw.protected, true)?,
            except: glob_set("except", &raw.except, false)?,
            protected_patterns: raw.protected,
            tables: raw.tables,
        })
    }

    /// Whether changing `path` (repo-relative, with `/`) waits for Jann: a `protected` glob
    /// matches it, whatever the case, and no `except` glob does, exactly.
    #[must_use]
    pub fn is_protected(&self, path: &str) -> bool {
        self.protected.is_match(path) && !self.except.is_match(path)
    }

    /// The `protected` globs as written.
    #[must_use]
    pub fn protected_patterns(&self) -> &[String] {
        &self.protected_patterns
    }

    /// The `[[tables]]` entries.
    #[must_use]
    pub fn tables(&self) -> &[TableRule] {
        &self.tables
    }

    /// The `<file>#<table>` of every `[[tables]]` entry whose parsed table differs between `from`
    /// and `to`, such as `Cargo.toml#workspace.lints`. A missing table and an empty one differ;
    /// reformatting a table changes nothing; a file that doesn't parse differs when its bytes do.
    ///
    /// # Errors
    /// [`GateError`] when git fails.
    pub async fn touched_tables(
        &self,
        checkout: &Checkout,
        from: &str,
        to: &str,
    ) -> Result<Vec<String>, GateError> {
        let mut touched = Vec::new();
        for rule in &self.tables {
            let before = table_state(checkout.read(from, &rule.file).await?, &rule.table);
            let after = table_state(checkout.read(to, &rule.file).await?, &rule.table);
            if before != after {
                touched.push(format!("{}#{}", rule.file, rule.table));
            }
        }
        Ok(touched)
    }
}

/// What a file says about a table, for comparing two commits.
#[derive(Debug, PartialEq)]
enum TableState {
    /// No such file.
    NoFile,
    /// The file is not TOML: its bytes stand for it.
    Unparsable(Vec<u8>),
    /// The table, or `None` when the file lacks it.
    Table(Option<toml::Value>),
}

fn table_state(content: Option<Vec<u8>>, table: &str) -> TableState {
    let Some(bytes) = content else {
        return TableState::NoFile;
    };
    let parsed = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|text| text.parse::<toml::Table>().ok());
    let Some(root) = parsed else {
        return TableState::Unparsable(bytes);
    };
    let mut parts = table.split('.');
    let found = parts
        .next()
        .and_then(|first| root.get(first))
        .and_then(|first| parts.try_fold(first, |value, key| value.get(key)));
    TableState::Table(found.cloned())
}

fn glob_set(key: &str, patterns: &[String], ignore_case: bool) -> Result<GlobSet, ConfigError> {
    let invalid = |message: String| ConfigError::Invalid {
        file: PROTECTED_FILE.to_owned(),
        key: key.to_owned(),
        message,
    };
    let mut set = GlobSetBuilder::new();
    for pattern in patterns {
        let glob = GlobBuilder::new(pattern)
            .literal_separator(true)
            .case_insensitive(ignore_case)
            .build()
            .map_err(|e| invalid(format!("`{pattern}` is not a glob: {}", e.kind())))?;
        set.add(glob);
    }
    set.build().map_err(|e| invalid(e.to_string()))
}
