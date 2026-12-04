//! The App's configuration and its client.

use std::fmt;
use std::path::{Path, PathBuf};

use jsonwebtoken::EncodingKey;

use super::auth::Installations;
use super::http;
use crate::ports::GithubError;

/// The environment variable that holds the App's id (R-r).
pub const APP_ID_VAR: &str = "LOOM_GITHUB_APP_ID";
/// The environment variable that holds the path of the App's private key file (R-r).
pub const KEY_FILE_VAR: &str = "LOOM_GITHUB_APP_KEY_FILE";

/// GitHub's REST API.
const GITHUB_API: &str = "https://api.github.com";

/// What the client needs to act as the Loom GitHub App.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppConfig {
    /// The App's id, from its settings page on GitHub.
    pub app_id: u64,
    /// The path of the App's private key (the `.pem` file GitHub generates). Only the path is
    /// held; the key is read when the client is made.
    pub key_file: PathBuf,
    /// Another base URL for GitHub's API; tests point it at a local mock. `None`: GitHub.
    pub api_base: Option<String>,
}

impl AppConfig {
    /// The configuration in the environment: [`APP_ID_VAR`] and [`KEY_FILE_VAR`].
    ///
    /// # Errors
    /// [`GithubError::Env`] when a variable is missing or the id is not a number.
    pub fn from_env() -> Result<Self, GithubError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// The configuration in the variables `lookup` answers, as [`AppConfig::from_env`] reads
    /// them from the environment.
    ///
    /// # Errors
    /// [`GithubError::Env`] when a variable is missing or the id is not a number.
    pub fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, GithubError> {
        let var = |name: &str| {
            lookup(name)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
                .ok_or_else(|| GithubError::Env {
                    name: name.to_owned(),
                    problem: "is not set".to_owned(),
                })
        };
        let app_id = var(APP_ID_VAR)?.parse().map_err(|_| GithubError::Env {
            name: APP_ID_VAR.to_owned(),
            problem: "is not a number (the App id from the App's settings page)".to_owned(),
        })?;
        Ok(Self {
            app_id,
            key_file: PathBuf::from(var(KEY_FILE_VAR)?),
            api_base: None,
        })
    }
}

/// The Loom GitHub App. It signs a short JWT as the App, finds the App's installation on each
/// repository it is asked about (once), and calls GitHub with that installation's token, which
/// it keeps until shortly before it expires.
pub struct AppClient {
    pub(super) app_id: u64,
    /// The private key; never printed (see the `Debug` impl).
    pub(super) key: EncodingKey,
    /// Where the key came from, for errors.
    pub(super) key_file: PathBuf,
    /// The base URL of the API, without a trailing `/`.
    pub(super) api_base: String,
    pub(super) http: reqwest::Client,
    pub(super) installations: Installations,
}

impl AppClient {
    /// The client of the App `config` describes. The key is read and tried (a JWT is signed
    /// with it) here, so a bad key fails at once.
    ///
    /// # Errors
    /// [`GithubError::KeyFile`] when the key file can't be read or holds no usable RSA key in
    /// PEM form (the error names the path, never the content); [`GithubError::Transport`] when
    /// the HTTP client can't be made.
    pub fn new(config: &AppConfig) -> Result<Self, GithubError> {
        let key = read_key(&config.key_file)?;
        let client = Self {
            app_id: config.app_id,
            key,
            key_file: config.key_file.clone(),
            api_base: config
                .api_base
                .as_deref()
                .unwrap_or(GITHUB_API)
                .trim_end_matches('/')
                .to_owned(),
            http: http::client()?,
            installations: Installations::default(),
        };
        client.jwt()?;
        Ok(client)
    }

    /// The App's id: the integration id its check runs carry.
    #[must_use]
    pub fn app_id(&self) -> u64 {
        self.app_id
    }
}

impl fmt::Debug for AppClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppClient")
            .field("app_id", &self.app_id)
            .field("api_base", &self.api_base)
            .finish_non_exhaustive()
    }
}

/// The RSA key in the PEM file at `path`. Neither the content nor the parser's message (which
/// could quote it) reaches the error.
fn read_key(path: &Path) -> Result<EncodingKey, GithubError> {
    let pem = std::fs::read(path).map_err(|error| GithubError::KeyFile {
        path: path.to_path_buf(),
        reason: error.to_string(),
    })?;
    EncodingKey::from_rsa_pem(&pem).map_err(|_| not_a_key(path))
}

/// The error of a key file that holds no usable key.
pub(super) fn not_a_key(path: &Path) -> GithubError {
    GithubError::KeyFile {
        path: path.to_path_buf(),
        reason:
            "holds no usable RSA private key in PEM form (the .pem file the App's settings page generates)"
                .to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            vars.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    // AC: TU-06.3
    #[test]
    fn the_configuration_comes_from_the_two_variables() {
        let config = AppConfig::from_lookup(lookup(&[
            (APP_ID_VAR, " 123 "),
            (KEY_FILE_VAR, "/keys/loom.pem"),
        ]));
        assert_eq!(
            config,
            Ok(AppConfig {
                app_id: 123,
                key_file: PathBuf::from("/keys/loom.pem"),
                api_base: None,
            })
        );
    }

    // AC: TU-06.3
    #[test]
    fn a_missing_or_bad_variable_is_named() {
        let missing = AppConfig::from_lookup(lookup(&[(APP_ID_VAR, "1")]));
        assert!(
            matches!(&missing, Err(GithubError::Env { name, .. }) if name == KEY_FILE_VAR),
            "{missing:?}"
        );
        let empty = AppConfig::from_lookup(lookup(&[(APP_ID_VAR, " "), (KEY_FILE_VAR, "k")]));
        assert!(
            matches!(&empty, Err(GithubError::Env { name, .. }) if name == APP_ID_VAR),
            "{empty:?}"
        );
        let bad = AppConfig::from_lookup(lookup(&[(APP_ID_VAR, "loom"), (KEY_FILE_VAR, "k")]));
        assert!(
            matches!(&bad, Err(GithubError::Env { name, problem }) if name == APP_ID_VAR && problem.contains("number")),
            "{bad:?}"
        );
    }
}
