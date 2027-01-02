//! The server's configuration (spec P05 R-r): one TOML file, read with `serde` and `toml`.
//!
//! The file holds the project's planning repo, the data directory, the loop's pace, the caps per
//! role, P03's [`RunConfig`], P06's audit times, the decider (R-b) and the **names** of the
//! environment variables that hold the secrets (T8): a value is read from the environment where it
//! is used and is never in a [`Config`], its `Debug` or an error. Unknown keys are errors.
//!
//! Unix only, like the server that reads it.

use std::path::PathBuf;
use std::time::Duration;

use crate::inspect::BUNDLE_DATA_BYTES;
use loom_run::capture::CaptureLimits;
use loom_run::check::DEFAULT_MAX_DOCUMENT_BYTES;
use loom_run::config::{KitRef, RunConfig};
use serde::{Deserialize, Deserializer};
use thiserror::Error;

use crate::audit_task::AuditConfig;
use crate::step::{Identity, RoleCaps};

/// The configuration could not be read. Its message never quotes the file's text: a value in the
/// wrong place may be a secret.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    /// The text is not valid configuration: bad TOML, a missing key or an unknown key.
    #[error("invalid configuration{}: {message}", at(*.line))]
    Invalid {
        /// What is wrong, as `toml` says it.
        message: String,
        /// The line of the fault, from 1.
        line: Option<usize>,
    },
    /// `[run]` set its own `data_dir`, which is the top-level key's.
    #[error("invalid configuration: `[run]` takes its data_dir from the top-level `data_dir`")]
    RunDataDir,
}

fn at(line: Option<usize>) -> String {
    line.map(|l| format!(" (line {l})")).unwrap_or_default()
}

/// The name of an environment variable. Deserializing refuses anything else, so that a secret
/// written where a name belongs is an error and never ends up in a `Debug` output or a message.
#[derive(Clone, PartialEq, Eq)]
pub struct VarName(String);

impl VarName {
    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn is_name(text: &str) -> bool {
        let mut chars = text.chars();
        chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    }
}

impl std::fmt::Debug for VarName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "VarName({})", self.0)
    }
}

impl<'de> Deserialize<'de> for VarName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        if Self::is_name(&text) {
            Ok(Self(text))
        } else {
            // The text is not echoed: it may be a secret.
            Err(serde::de::Error::custom(
                "not the name of an environment variable (the file holds names, never values)",
            ))
        }
    }
}

/// The planning repo.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Planning {
    /// Its remote URL; the `owner/name` that `gh` takes is the URL's last two segments.
    pub url: String,
    /// Its branch.
    #[serde(default = "main_branch")]
    pub branch: String,
}

fn main_branch() -> String {
    "main".to_owned()
}

/// The names of the variables that hold the secrets. The values are read where they are used.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct EnvNames {
    /// The PostgreSQL URL.
    pub database_url: VarName,
    /// The Claude token the workers get.
    pub claude_token: VarName,
    /// The GitHub token of the workers; Loom's own `gh` calls on and pushes to the component
    /// repositories use it too.
    pub github_token: VarName,
    /// The token of Loom's pushes to the planning repo and of its `gh` calls on it (the slicing
    /// pull requests).
    pub planning_token: VarName,
}

impl Default for EnvNames {
    fn default() -> Self {
        let name = |n: &str| VarName(n.to_owned());
        Self {
            database_url: name("LOOM_DATABASE_URL"),
            claude_token: name("LOOM_CLAUDE_TOKEN"),
            github_token: name("LOOM_WORKER_GITHUB_TOKEN"),
            planning_token: name("LOOM_PLANNING_TOKEN"),
        }
    }
}

/// P06's audit values as the file spells them; absent keys keep [`AuditConfig::default`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct AuditSection {
    /// `"HH:MM"`, UTC.
    nightly_at: Option<String>,
    paused_poll_secs: Option<u64>,
}

impl AuditSection {
    fn resolve(&self) -> Result<AuditConfig, String> {
        let mut config = AuditConfig::default();
        if let Some(text) = &self.nightly_at {
            let bad = || "audit.nightly_at must be a time of day as \"HH:MM\"".to_owned();
            let (h, m) = text.split_once(':').ok_or_else(bad)?;
            let parse = |s: &str| s.parse::<u8>().map_err(|_| bad());
            config.nightly_at = time::Time::from_hms(parse(h)?, parse(m)?, 0).map_err(|_| bad())?;
        }
        if let Some(secs) = self.paused_poll_secs {
            config.paused_poll = Duration::from_secs(secs);
        }
        Ok(config)
    }
}

/// `[capture]` as the file spells it; absent keys keep the defaults of R-ab.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct CaptureSection {
    timeout_secs: Option<u64>,
    max_bundle_bytes: Option<u64>,
    max_log_bytes: Option<u64>,
    max_document_bytes: Option<u64>,
    image: Option<String>,
}

impl CaptureSection {
    /// The capture's configuration; the image defaults to the worker image `run_image`.
    fn resolve(self, run_image: &str) -> Result<CaptureConfig, String> {
        let defaults = CaptureLimits::default();
        let limits = CaptureLimits {
            timeout: self
                .timeout_secs
                .map_or(defaults.timeout, Duration::from_secs),
            max_bundle_bytes: self.max_bundle_bytes.unwrap_or(defaults.max_bundle_bytes),
            max_log_bytes: self.max_log_bytes.unwrap_or(defaults.max_log_bytes),
            export_time: defaults.export_time,
        };
        let max_document_bytes = self
            .max_document_bytes
            .unwrap_or(DEFAULT_MAX_DOCUMENT_BYTES);
        for (key, value) in [
            ("timeout_secs", limits.timeout.as_secs()),
            ("max_bundle_bytes", limits.max_bundle_bytes),
            ("max_log_bytes", limits.max_log_bytes),
            ("max_document_bytes", max_document_bytes),
        ] {
            if value == 0 {
                return Err(format!("capture.{key} must be at least 1"));
            }
        }
        // `CapturedView` reads a document under git's data cap and asserts it is not over it.
        if max_document_bytes > BUNDLE_DATA_BYTES {
            return Err(format!(
                "capture.max_document_bytes must be at most {BUNDLE_DATA_BYTES}"
            ));
        }
        let image = match self.image {
            Some(image) if image.is_empty() => {
                return Err("capture.image must not be empty".to_owned());
            }
            Some(image) => image,
            None => run_image.to_owned(),
        };
        Ok(CaptureConfig {
            limits,
            max_document_bytes,
            image,
        })
    }
}

/// The capture of each run (spec §10.2): its caps (R-ab) and its image (R-ad).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureConfig {
    /// The wall time (`timeout_secs`, 120 s), the bundle's cap (1 GiB) and each log's (16 MiB).
    pub limits: CaptureLimits,
    /// The most an approved document sent with an approval call may hold (1 MiB).
    pub max_document_bytes: u64,
    /// The image the capture runs in; the worker image (`[run] image`) unless set.
    pub image: String,
}

/// The file as `serde` reads it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    project: String,
    data_dir: PathBuf,
    planning: Planning,
    #[serde(default = "default_poll")]
    poll_interval_secs: u64,
    #[serde(default = "default_grace")]
    shutdown_grace_secs: u64,
    #[serde(default = "default_sync")]
    state_sync_interval_secs: u64,
    #[serde(default = "default_max_runs")]
    max_runs: usize,
    kit: KitRef,
    model: Option<String>,
    identity: Option<Identity>,
    #[serde(default)]
    caps: RoleCaps,
    run: toml::Table,
    #[serde(default)]
    audit: AuditSection,
    #[serde(default)]
    env: EnvNames,
    #[serde(default)]
    capture: CaptureSection,
    decider: Option<toml::Table>,
}

const fn default_poll() -> u64 {
    60
}
const fn default_grace() -> u64 {
    30
}
/// The least time between two commits of the state mirror, and the default: TU-02.3 batches them at
/// most once a minute (P02 R-m).
const MIN_SYNC_SECS: u64 = 60;
const fn default_sync() -> u64 {
    MIN_SYNC_SECS
}
const fn default_max_runs() -> usize {
    1
}

/// The server's configuration.
#[derive(Debug, Clone)]
pub struct Config {
    /// The project's id.
    pub project: String,
    /// Where Loom keeps its clones, mirrors and run directories: an absolute path.
    pub data_dir: PathBuf,
    /// The planning repo.
    pub planning: Planning,
    /// How often the planning repo is polled (default 60 s).
    pub poll_interval: Duration,
    /// How long a shutdown waits for steps in progress (default 30 s).
    pub shutdown_grace: Duration,
    /// How long the state sync collects changes before it flushes (default 60 s, which is also the least).
    pub state_sync_interval: Duration,
    /// How many runs may run at once (default 1).
    pub max_runs: usize,
    /// The pinned workflow kit every run gets.
    pub kit: KitRef,
    /// The model of the runs, or the CLI's default.
    pub model: Option<String>,
    /// Who Loom's own commits are by; git's configuration decides when absent.
    pub identity: Option<Identity>,
    /// The caps per role.
    pub caps: RoleCaps,
    /// P03's configuration; its `data_dir` is the top-level one.
    pub run: RunConfig,
    /// P06's audit times.
    pub audit: AuditConfig,
    /// The names of the secrets' variables.
    pub env: EnvNames,
    /// The capture of each run.
    pub capture: CaptureConfig,
    /// The `[decider]` table, when there is one (R-b).
    pub decider: Option<toml::Table>,
}

impl Config {
    /// Reads the configuration from TOML.
    ///
    /// # Errors
    /// [`ConfigError`] for bad TOML, a missing key, an unknown key or a bad value.
    pub fn from_toml(text: &str) -> Result<Self, ConfigError> {
        let raw: Raw = toml::from_str(text).map_err(|e| ConfigError::Invalid {
            message: e.message().to_owned(),
            line: e.span().map(|s| {
                text.get(..s.start)
                    .unwrap_or_default()
                    .matches('\n')
                    .count()
                    + 1
            }),
        })?;
        // Zero would panic the loop's timer, or never let a run start.
        for (key, value, least) in [
            ("poll_interval_secs", raw.poll_interval_secs, 1),
            (
                "max_runs",
                u64::try_from(raw.max_runs).unwrap_or(u64::MAX),
                1,
            ),
            (
                "state_sync_interval_secs",
                raw.state_sync_interval_secs,
                MIN_SYNC_SECS,
            ),
        ] {
            if value < least {
                return Err(ConfigError::Invalid {
                    message: format!("{key} must be at least {least}"),
                    line: None,
                });
            }
        }
        // Loom starts git, `gh` and Podman in folders of their own, and mounts paths of this one.
        if !raw.data_dir.is_absolute() {
            return Err(ConfigError::Invalid {
                message: format!(
                    "data_dir must be an absolute path, not `{}`",
                    raw.data_dir.display()
                ),
                line: None,
            });
        }
        let mut run = raw.run;
        if run.contains_key("data_dir") {
            return Err(ConfigError::RunDataDir);
        }
        run.insert(
            "data_dir".to_owned(),
            toml::Value::String(raw.data_dir.to_string_lossy().into_owned()),
        );
        let run = toml::Value::Table(run)
            .try_into::<RunConfig>()
            .map_err(|e| ConfigError::Invalid {
                message: format!("[run]: {}", e.message()),
                line: None,
            })?;
        let audit = raw
            .audit
            .resolve()
            .map_err(|message| ConfigError::Invalid {
                message,
                line: None,
            })?;
        let capture = raw
            .capture
            .resolve(&run.image)
            .map_err(|message| ConfigError::Invalid {
                message,
                line: None,
            })?;
        Ok(Self {
            project: raw.project,
            data_dir: raw.data_dir,
            planning: raw.planning,
            poll_interval: Duration::from_secs(raw.poll_interval_secs),
            shutdown_grace: Duration::from_secs(raw.shutdown_grace_secs),
            state_sync_interval: Duration::from_secs(raw.state_sync_interval_secs),
            max_runs: raw.max_runs,
            kit: raw.kit,
            model: raw.model,
            identity: raw.identity,
            caps: raw.caps,
            run,
            audit,
            env: raw.env,
            capture,
            decider: raw.decider,
        })
    }
}
