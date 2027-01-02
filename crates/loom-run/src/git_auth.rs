//! How Loom signs in to a git host (T8): a token that lives in an environment variable, named in
//! the configuration, and reaches git only through git's own environment.
//!
//! A token is never an argument (an argument shows in `ps` and in error messages): [`GitAuth`] hands
//! git a credential helper through `GIT_CONFIG_*` that reads the token from a variable of git's
//! environment, and scrubs the token from what git says. The runs' mirrors and kits, and in `loom` the
//! poller, the state sync, the server's clones and the steps' pushes all go through it. Nothing of a
//! token is written into a clone's configuration.

use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use thiserror::Error;

use crate::git::{self, GitError};

/// A network git command that did not run or did not succeed.
#[derive(Debug, Error)]
pub enum AuthError {
    /// The token variable is not set (or empty); only its name is said.
    #[error("the token variable `{var}` is not set")]
    MissingToken {
        /// The variable's name.
        var: String,
    },
    /// Git failed; the token is scrubbed from its message.
    #[error(transparent)]
    Git(#[from] GitError),
}

/// The environment git is given and the token to scrub from what it says.
type Credentials = (Vec<(String, String)>, Option<String>);

type EnvSource = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The variable that holds the token in git's environment; the helper reads it.
const TOKEN_ENV: &str = "LOOM_GIT_PUSH_TOKEN";

/// The credential helper: a shell function that answers git with the token from [`TOKEN_ENV`].
const HELPER: &str =
    "!f() { echo username=x-access-token; echo \"password=$LOOM_GIT_PUSH_TOKEN\"; }; f";

/// The token Loom uses for a git host, by the name of its variable.
#[derive(Clone)]
pub struct GitAuth {
    token_var: Option<String>,
    source: EnvSource,
}

impl std::fmt::Debug for GitAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GitAuth")
            .field("token_var", &self.token_var)
            .finish_non_exhaustive()
    }
}

impl GitAuth {
    /// No token: git reaches the host with the credentials it already has (a local path, or a
    /// helper the machine is set up with).
    #[must_use]
    pub fn ambient() -> Self {
        Self {
            token_var: None,
            source: Arc::new(|name| std::env::var(name).ok()),
        }
    }

    /// Signs in with the token in the environment variable `var`, read on every call.
    #[must_use]
    pub fn with_token_var(var: impl Into<String>) -> Self {
        Self {
            token_var: Some(var.into()),
            ..Self::ambient()
        }
    }

    /// Reads variables through `source` instead of the process environment (tests).
    #[must_use]
    pub fn with_env_source(
        mut self,
        source: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.source = Arc::new(source);
        self
    }

    /// The environment git is given, and the token to scrub from its messages.
    fn env(&self) -> Result<Credentials, AuthError> {
        let Some(var) = &self.token_var else {
            return Ok((Vec::new(), None));
        };
        let token = (self.source)(var)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| AuthError::MissingToken { var: var.clone() })?;
        // Git inherits no `GIT_CONFIG_*` from Loom (`crate::git`'s environment allowlist, spec
        // H7), so these are the only entries: the first clears any helper the host configures,
        // the second reads the token.
        let env = vec![
            ("GIT_CONFIG_COUNT".to_owned(), "2".to_owned()),
            ("GIT_CONFIG_KEY_0".to_owned(), "credential.helper".into()),
            ("GIT_CONFIG_VALUE_0".to_owned(), String::new()),
            ("GIT_CONFIG_KEY_1".to_owned(), "credential.helper".into()),
            ("GIT_CONFIG_VALUE_1".to_owned(), HELPER.into()),
            (TOKEN_ENV.to_owned(), token.clone()),
        ];
        Ok((env, Some(token)))
    }

    /// Runs `git <args>` against a remote with this token, under `limit`.
    ///
    /// # Errors
    /// [`AuthError::MissingToken`] when the variable is not set; [`AuthError::Git`] when git
    /// fails, with the token scrubbed.
    pub async fn network(
        &self,
        cwd: Option<&Path>,
        args: &[&OsStr],
        limit: Duration,
    ) -> Result<String, AuthError> {
        let (env, token) = self.env()?;
        git::run_network_env(cwd, args, limit, &env)
            .await
            .map_err(|e| AuthError::Git(scrub(e, token.as_deref())))
    }

    /// The commit the branch `branch` of `remote` (a URL, or a remote of the repository at `cwd`)
    /// points at; `None` when it has no such branch.
    ///
    /// Git lists every ref whose name *ends* in the one it is asked for, such as the branch
    /// `a/refs/heads/<branch>`, so only the line with the exact ref counts.
    ///
    /// # Errors
    /// As [`GitAuth::network`].
    pub async fn tip(
        &self,
        cwd: Option<&Path>,
        remote: &str,
        branch: &str,
    ) -> Result<Option<String>, AuthError> {
        let reference = format!("refs/heads/{branch}");
        let args = ["ls-remote", "--", remote, &reference].map(OsStr::new);
        let listed = self.network(cwd, &args, git::FETCH_LIMIT).await?;
        Ok(listed.lines().find_map(|line| {
            line.split_once('\t')
                .filter(|(_, name)| *name == reference)
                .map(|(sha, _)| sha.to_owned())
        }))
    }

    /// The environment git would get, for tests that check what authenticates.
    #[cfg(test)]
    fn env_for_test(&self) -> Result<Credentials, AuthError> {
        self.env()
    }
}

/// Removes the token from what git said.
fn scrub(error: GitError, token: Option<&str>) -> GitError {
    match (error, token) {
        (
            GitError::Failed {
                command,
                status,
                stderr,
            },
            Some(token),
        ) => GitError::Failed {
            command,
            status,
            stderr: stderr.replace(token, "***"),
        },
        (error, _) => error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ambient_adds_nothing_and_a_token_goes_in_the_environment_only() {
        let (env, token) = GitAuth::ambient().env_for_test().expect("ambient");
        assert!(env.is_empty() && token.is_none());
        let auth =
            GitAuth::with_token_var("T").with_env_source(|n| (n == "T").then(|| "s3".into()));
        let (env, token) = auth.env_for_test().expect("token");
        assert_eq!(token.as_deref(), Some("s3"));
        assert!(env.contains(&(TOKEN_ENV.to_owned(), "s3".to_owned())));
        assert!(!format!("{auth:?}").contains("s3"));
        assert!(
            env.iter()
                .filter(|(k, _)| k.starts_with("GIT_CONFIG_"))
                .all(|(_, v)| !v.contains("s3"))
        );
    }

    /// Runs the git alias `script` (a shell command) through `auth`.
    #[cfg(unix)]
    async fn alias(auth: &GitAuth, script: &str) -> Result<String, AuthError> {
        let define = format!("alias.probe=!{script}");
        let words = ["-c", define.as_str(), "probe"];
        let args: Vec<&OsStr> = words.iter().map(OsStr::new).collect();
        auth.network(None, &args, Duration::from_secs(30)).await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_token_reaches_gits_environment_and_the_helper_reads_it_there() {
        let auth =
            GitAuth::with_token_var("T").with_env_source(|n| (n == "T").then(|| "s3cr3t".into()));
        // Git's own environment has the token ...
        let seen = alias(&auth, "printenv LOOM_GIT_PUSH_TOKEN").await.ok();
        assert_eq!(seen.as_deref(), Some("s3cr3t"));
        // ... and the helper git is configured with reads it there, never holding it.
        let helpers = alias(&auth, "git config --get-all credential.helper")
            .await
            .ok();
        let helpers = helpers.unwrap_or_default();
        assert!(helpers.contains("$LOOM_GIT_PUSH_TOKEN"), "{helpers}");
        assert!(!helpers.contains("s3cr3t"), "{helpers}");
        // Without a token var, git gets nothing of it.
        let seen = alias(&GitAuth::ambient(), "printenv LOOM_GIT_PUSH_TOKEN").await;
        assert!(seen.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_token_is_scrubbed_from_what_git_says() {
        let auth =
            GitAuth::with_token_var("T").with_env_source(|n| (n == "T").then(|| "s3cr3t".into()));
        let error = alias(&auth, "echo token=$LOOM_GIT_PUSH_TOKEN >&2; exit 1")
            .await
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(error.contains("token=***"), "{error}");
        assert!(!error.contains("s3cr3t"), "{error}");
    }

    #[test]
    fn a_missing_or_empty_token_is_named() {
        for value in [None, Some(String::new())] {
            let auth = GitAuth::with_token_var("T").with_env_source(move |_| value.clone());
            let error = auth.env_for_test().err().map(|e| e.to_string());
            assert_eq!(error.as_deref(), Some("the token variable `T` is not set"));
        }
    }
}
