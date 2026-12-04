//! What `loom audit` and `loom contract` need to run, from the flags and the environment (R-v:
//! there is no config file).

use std::path::PathBuf;

use loom_gate::github::AppConfig;
use loom_gate::ports::GithubError;

/// The environment variable that names the folder of Loom's clones.
pub const DATA_DIR_VAR: &str = "LOOM_DATA_DIR";
/// The folder of the clones when neither the flag nor the variable names one.
pub const DEFAULT_DATA_DIR: &str = ".loom-data";

/// The configuration of the two GitHub commands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateConfig {
    /// The planning repo, when `--plan` was given.
    pub plan: Option<PathBuf>,
    /// Where the clones live: `--data-dir`, else [`DATA_DIR_VAR`], else [`DEFAULT_DATA_DIR`].
    pub data_dir: PathBuf,
    /// The Loom GitHub App (R-r): its id and key file from the environment.
    pub app: AppConfig,
}

impl GateConfig {
    /// The configuration from the flags and the variables `lookup` answers.
    ///
    /// # Errors
    /// [`GithubError::Env`] when the App's id or key file is not set, or the id is no number.
    pub fn resolve(
        plan: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        lookup: &dyn Fn(&str) -> Option<String>,
    ) -> Result<Self, GithubError> {
        let data_dir = data_dir
            .or_else(|| {
                lookup(DATA_DIR_VAR)
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from)
            })
            .unwrap_or_else(|| PathBuf::from(DEFAULT_DATA_DIR));
        Ok(Self {
            plan,
            data_dir,
            app: AppConfig::from_lookup(lookup)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(name: &str) -> Option<String> {
        match name {
            "LOOM_GITHUB_APP_ID" => Some("12".to_owned()),
            "LOOM_GITHUB_APP_KEY_FILE" => Some("key.pem".to_owned()),
            "LOOM_DATA_DIR" => Some("from-env".to_owned()),
            _ => None,
        }
    }

    // AC: TU-06.2
    #[test]
    fn the_flag_beats_the_variable_and_the_default_is_local() {
        let flag = GateConfig::resolve(None, Some("flag".into()), &env);
        assert_eq!(flag.map(|c| c.data_dir), Ok(PathBuf::from("flag")));
        let var = GateConfig::resolve(None, None, &env);
        assert_eq!(var.map(|c| c.data_dir), Ok(PathBuf::from("from-env")));
        let bare = |name: &str| env(name).filter(|_| name != "LOOM_DATA_DIR");
        let default = GateConfig::resolve(None, None, &bare);
        assert_eq!(default.map(|c| c.data_dir), Ok(PathBuf::from(".loom-data")));
    }

    // AC: TU-06.2
    #[test]
    fn a_missing_app_variable_is_named() {
        let error = GateConfig::resolve(None, None, &|_| None);
        let message = error.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(message.contains("LOOM_GITHUB_APP_ID"), "{message}");
    }
}
