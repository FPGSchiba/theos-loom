//! `_state/<component>/component.toml`: the mirror of a component's status (P06 spec §5.11).

use std::collections::BTreeSet;

use loom_core::component::{ComponentStatus, PauseCause};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::format::Format;
use crate::finding::Finding;
use crate::parse::parse_error;
use crate::parse::toml_file::toml_file;

/// The status of one component, as `loom`'s state sync writes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentMirror {
    /// Settings format; must be 1.
    pub format: Format,
    /// Active, or paused by one cause per kind.
    pub status: ComponentStatus,
}

/// `status = "..."` on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum DiskStatus {
    Active,
    Paused,
}

/// The on-disk shape of [`ComponentMirror`]: `status` plus one `[[causes]]` table per cause.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct DiskMirror {
    /// Settings format; must be 1.
    format: Format,
    /// `active`, or `paused` with at least one cause.
    status: DiskStatus,
    /// Why the component is paused, one table per kind; absent when active.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    causes: Vec<DiskCause>,
}

/// One `[[causes]]` table.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
enum DiskCause {
    /// The audit found violated rules.
    Drift {
        /// The violated rules.
        rules: BTreeSet<String>,
    },
    /// Jann paused it.
    Jann,
    /// The main branch is red.
    RedMain,
}

impl From<DiskCause> for PauseCause {
    fn from(cause: DiskCause) -> PauseCause {
        match cause {
            DiskCause::Drift { rules } => PauseCause::Drift { rules },
            DiskCause::Jann => PauseCause::Jann,
            DiskCause::RedMain => PauseCause::RedMain,
        }
    }
}

impl From<&PauseCause> for DiskCause {
    fn from(cause: &PauseCause) -> DiskCause {
        match cause {
            PauseCause::Drift { rules } => DiskCause::Drift {
                rules: rules.clone(),
            },
            PauseCause::Jann => DiskCause::Jann,
            PauseCause::RedMain => DiskCause::RedMain,
        }
    }
}

impl JsonSchema for ComponentMirror {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        DiskMirror::schema_name()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        DiskMirror::json_schema(generator)
    }
}

impl ComponentMirror {
    /// A mirror of `status`.
    #[must_use]
    pub fn new(status: ComponentStatus) -> ComponentMirror {
        ComponentMirror {
            format: Format,
            status,
        }
    }

    /// Parses the text of the component mirror at `path`.
    ///
    /// # Errors
    /// A `parse` or `unknown-key` [`Finding`]; also a `parse` finding when `status` and `causes`
    /// disagree or two causes have one kind.
    pub fn parse(path: &str, text: &str) -> Result<ComponentMirror, Finding> {
        let disk: DiskMirror = toml_file(path, text)?;
        let fail = |detail: &str| parse_error(path, detail, None);
        let status = match (disk.status, disk.causes.is_empty()) {
            (DiskStatus::Active, true) => ComponentStatus::Active,
            (DiskStatus::Active, false) => {
                return Err(fail("`status = \"active\"` must have no `[[causes]]`"));
            }
            (DiskStatus::Paused, true) => {
                return Err(fail(
                    "`status = \"paused\"` needs at least one `[[causes]]`",
                ));
            }
            (DiskStatus::Paused, false) => {
                let causes: Vec<PauseCause> = disk.causes.into_iter().map(Into::into).collect();
                let mut kinds = BTreeSet::new();
                if let Some(twice) = causes.iter().find(|c| !kinds.insert(c.kind())) {
                    return Err(fail(&format!(
                        "two `[[causes]]` of kind {:?}",
                        twice.kind()
                    )));
                }
                causes
                    .into_iter()
                    .fold(ComponentStatus::Active, ComponentStatus::with)
            }
        };
        Ok(ComponentMirror::new(status))
    }

    /// The file text: deterministic, causes sorted by kind.
    ///
    /// # Errors
    /// When TOML serialization fails.
    pub fn render(&self) -> Result<String, toml::ser::Error> {
        let (status, causes) = match &self.status {
            ComponentStatus::Active => (DiskStatus::Active, Vec::new()),
            ComponentStatus::Paused { causes } => {
                (DiskStatus::Paused, causes.iter().map(Into::into).collect())
            }
        };
        toml::to_string(&DiskMirror {
            format: self.format,
            status,
            causes,
        })
    }
}
