//! Configuration of the runtime and the description of one run (spec §5.2).

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use thiserror::Error;

use crate::caps::Caps;
use crate::prices::ModelPrice;

const DEFAULT_PRICE_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";

/// The configuration could not be read.
#[derive(Debug, Error)]
pub enum ConfigError {
    /// The text is not valid configuration: bad TOML, a missing key or an unknown key.
    #[error("invalid run configuration: {0}")]
    Invalid(#[from] toml::de::Error),
}

/// Configuration per Loom installation.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunConfig {
    /// Mirrors, kit checkouts and run directories live under it.
    pub data_dir: PathBuf,
    /// Path of the Podman binary.
    #[serde(default = "default_podman")]
    pub podman: String,
    /// The worker image.
    pub image: String,
    /// The proxy (Squid) image, by digest.
    pub proxy_image: String,
    /// The network the proxy uses to reach the outside; created when missing.
    #[serde(default = "default_egress_network")]
    pub egress_network: String,
    /// Address ranges (CIDR text) to block on top of the fixed private ones.
    #[serde(default)]
    pub blocked_ranges: Vec<String>,
    /// Names of environment variables passed into the container; never their values.
    #[serde(default)]
    pub credentials: Vec<String>,
    /// The price list and its overrides.
    #[serde(default)]
    pub prices: PricesConfig,
    /// Keep the run directory after the run ends (R-j).
    #[serde(default)]
    pub keep_run_dirs: bool,
}

/// Where prices come from.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PricesConfig {
    /// URL of the public price list.
    #[serde(default = "default_price_url")]
    pub url: String,
    /// Prices that replace the list's, by model name.
    #[serde(default)]
    pub overrides: BTreeMap<String, ModelPrice>,
}

impl Default for PricesConfig {
    fn default() -> Self {
        Self {
            url: default_price_url(),
            overrides: BTreeMap::new(),
        }
    }
}

fn default_podman() -> String {
    "podman".to_owned()
}

fn default_egress_network() -> String {
    "loom-egress".to_owned()
}

fn default_price_url() -> String {
    DEFAULT_PRICE_URL.to_owned()
}

impl RunConfig {
    /// Reads the configuration from TOML.
    ///
    /// # Errors
    /// [`ConfigError::Invalid`] for bad TOML, a missing required key or an unknown key.
    pub fn from_toml(text: &str) -> Result<Self, ConfigError> {
        Ok(toml::from_str(text)?)
    }
}

/// A pinned version of the workflow kit.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KitRef {
    /// The kit's git repository.
    pub repository: String,
    /// The tag or branch to check out.
    pub version: String,
}

/// Everything one run needs to know.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunSpec {
    /// The story's key, such as `ED-12`.
    pub story_key: String,
    /// The component repository.
    pub repo_url: String,
    /// The same repository as `owner/name`: where a fault of its clone is told to have happened.
    pub repo_slug: String,
    /// The id of the component the story belongs to: where a bad `component.toml` is told. `None`
    /// for a run that clones the planning repository (a slicer's): a bad URL or default branch is
    /// then that repository's.
    pub component: Option<String>,
    /// The story branch; created from the default branch when it does not exist.
    pub story_branch: String,
    /// The repository's default branch.
    pub default_branch: String,
    /// The workflow kit.
    pub kit: KitRef,
    /// The kit's repository as `owner/name`: where a fault of its fetch is told (its URL is
    /// never a place: it may hold a credential).
    pub kit_slug: String,
    /// The prompt, given to the CLI on stdin.
    pub prompt: String,
    /// The model, or the CLI's default.
    #[serde(default)]
    pub model: Option<String>,
    /// Extra CLI arguments.
    #[serde(default)]
    pub extra_args: Vec<String>,
    /// The caps of the run.
    #[serde(default)]
    pub caps: Caps,
    /// Extra environment variables of the run's CLI: names and values, never secrets (a
    /// secret goes by name through [`RunConfig::credentials`]).
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Extra read-only mounts into the container (the local launcher ignores them).
    #[serde(default)]
    pub mounts: Vec<Mount>,
}

/// A host path mounted read-only into the run's container.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mount {
    /// The path on the host; absolute.
    pub host: PathBuf,
    /// Where it appears in the container; an absolute path without `..`.
    pub container: String,
}

/// The proxy variables Loom sets in every container.
pub(crate) const PROXY_VARS: [&str; 4] = ["HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy"];

/// Whether a run's `env` may not set `name`: Loom sets it itself.
pub(crate) fn is_reserved_env(name: &str) -> bool {
    name == "KIT_DIR" || PROXY_VARS.contains(&name)
}

/// Whether `path` is an absolute host path that `-v host:container:ro,z` reads as one path: UTF-8,
/// and no `:` or `,` in its components (a Windows drive prefix is not a component, so it passes).
fn is_host_path(path: &Path) -> bool {
    path.is_absolute()
        && path.to_str().is_some()
        && path.components().all(|c| match c {
            Component::Normal(part) => !part.to_string_lossy().contains([':', ',']),
            _ => true,
        })
}

/// A [`RunSpec`] that cannot be run.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SpecError {
    /// An `env` name that is not a plain variable name.
    #[error("{0:?} is not an environment variable name")]
    BadEnvName(String),
    /// An `env` name Loom sets itself or passes as a credential.
    #[error("the environment variable {0} is reserved")]
    ReservedEnvName(String),
    /// A mount whose host path is not absolute, not UTF-8 or contains `:` or `,`, or whose
    /// container path is not a plain absolute path.
    #[error("invalid mount {host:?} to {container:?}")]
    BadMount {
        /// The mount's host path.
        host: PathBuf,
        /// The mount's container path.
        container: String,
    },
}

/// Whether `name` is a plain variable name: `NAME=value` would put a value on a command line.
pub(crate) fn is_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether `path` is an absolute container path that `-v host:path:ro,z` reads as one path.
fn is_container_path(path: &str) -> bool {
    path.starts_with('/')
        && !path.contains([':', ',', '\\'])
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::RootDir | Component::Normal(_)))
}

impl RunSpec {
    /// Checks what no launcher should have to: the names in `env` and the paths in `mounts`.
    ///
    /// # Errors
    /// [`SpecError`] for a bad or reserved variable name, or a bad mount.
    pub fn validate(&self, config: &RunConfig) -> Result<(), SpecError> {
        for name in self.env.keys() {
            if !is_env_name(name) {
                return Err(SpecError::BadEnvName(name.clone()));
            }
            if is_reserved_env(name) || config.credentials.contains(name) {
                return Err(SpecError::ReservedEnvName(name.clone()));
            }
        }
        for mount in &self.mounts {
            if !is_host_path(&mount.host) || !is_container_path(&mount.container) {
                return Err(SpecError::BadMount {
                    host: mount.host.clone(),
                    container: mount.container.clone(),
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Mount, RunConfig, RunSpec, SpecError};

    const MINIMAL: &str = "data_dir = 'd'\nimage = 'i'\nproxy_image = 'p'\n";

    #[test]
    fn defaults_apply_to_a_minimal_config() {
        let config = RunConfig::from_toml(MINIMAL).expect("parses");
        assert_eq!(config.podman, "podman");
        assert_eq!(config.egress_network, "loom-egress");
        assert!(!config.keep_run_dirs);
        assert!(
            config
                .prices
                .url
                .contains("model_prices_and_context_window.json")
        );
    }

    #[test]
    fn prices_overrides_are_read() {
        let text = format!("{MINIMAL}[prices.overrides.\"my-model\"]\ninput = 0.5\n");
        let config = RunConfig::from_toml(&text).expect("parses");
        assert_eq!(config.prices.overrides["my-model"].input, Some(0.5));
    }

    #[test]
    fn an_unknown_config_key_is_an_error() {
        assert!(RunConfig::from_toml(&format!("{MINIMAL}colour = 'red'\n")).is_err());
        assert!(
            RunConfig::from_toml(&format!("{MINIMAL}[prices]\nurl = 'u'\nbogus = 1\n")).is_err()
        );
    }

    fn spec() -> RunSpec {
        RunSpec {
            story_key: "ED-1".into(),
            repo_url: "r".into(),
            repo_slug: "o/n".into(),
            component: Some("c".into()),
            story_branch: "b".into(),
            default_branch: "main".into(),
            kit: super::KitRef {
                repository: "k".into(),
                version: "v".into(),
            },
            kit_slug: "k/kit".into(),
            prompt: "p".into(),
            model: None,
            extra_args: Vec::new(),
            caps: crate::caps::Caps::default(),
            env: [("LOOM_ROLE".to_owned(), "refiner".to_owned())].into(),
            mounts: vec![Mount {
                host: std::env::temp_dir(),
                container: "/loom/brief.json".into(),
            }],
        }
    }

    // AC: TU-04.5
    #[test]
    fn a_good_env_and_mount_validate() {
        let config = RunConfig::from_toml(MINIMAL).expect("parses");
        assert_eq!(spec().validate(&config), Ok(()));
    }

    // AC: TU-04.5
    #[test]
    fn bad_env_names_are_refused() {
        let config =
            RunConfig::from_toml(&format!("{MINIMAL}credentials = ['GH_TOKEN']\n")).expect("c");
        for (name, reserved) in [
            ("A=b", false),
            ("1X", false),
            ("", false),
            ("KIT_DIR", true),
            ("https_proxy", true),
            ("GH_TOKEN", true),
        ] {
            let mut spec = spec();
            spec.env.insert(name.to_owned(), "v".to_owned());
            let error = spec.validate(&config).expect_err(name);
            assert_eq!(
                matches!(error, SpecError::ReservedEnvName(_)),
                reserved,
                "{name}"
            );
        }
    }

    // AC: TU-04.5
    #[test]
    fn bad_mounts_are_refused() {
        let config = RunConfig::from_toml(MINIMAL).expect("parses");
        for container in ["rel/x", "/a/../b", "/a:b", "/a,b", ""] {
            let mut spec = spec();
            spec.mounts[0].container = container.to_owned();
            assert!(
                matches!(spec.validate(&config), Err(SpecError::BadMount { .. })),
                "{container}"
            );
        }
        for host in ["relative", "a:b", "a,b"] {
            let mut spec = spec();
            spec.mounts[0].host = if host == "relative" {
                host.into()
            } else {
                std::env::temp_dir().join(host)
            };
            assert!(
                matches!(spec.validate(&config), Err(SpecError::BadMount { .. })),
                "{host}"
            );
        }
    }

    // AC: TU-04.5
    #[test]
    fn a_non_utf8_mount_host_is_refused() {
        #[cfg(unix)]
        let host: std::path::PathBuf = {
            use std::os::unix::ffi::OsStrExt;
            std::ffi::OsStr::from_bytes(b"/tmp/\xff").into()
        };
        #[cfg(windows)]
        let host: std::path::PathBuf = {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(&[0x43, 0x3A, 0x5C, 0xD800]).into()
        };
        let config = RunConfig::from_toml(MINIMAL).expect("parses");
        let mut spec = spec();
        spec.mounts[0].host = host;
        assert!(matches!(
            spec.validate(&config),
            Err(SpecError::BadMount { .. })
        ));
    }
}
