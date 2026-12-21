//! Loom's own git operations against a remote (T5): pushing a run's work, and the lookups and
//! lease-guarded rewrites a retry needs.
//!
//! Everything goes through the `git` CLI, in `loom_run::git`'s network runner. A token is never an
//! argument: [`Remote`] hands git a credential helper through the environment that reads the
//! token from a variable of git's own environment, and scrubs the token from what git says.

use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;

use loom_run::git::{self, FETCH_LIMIT, GitError};

use super::StepError;

/// The environment git is given and the token to scrub from what it says.
type Credentials = (Vec<(String, String)>, Option<String>);

type EnvSource = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The variable that holds the token in git's environment; the helper reads it.
const TOKEN_ENV: &str = "LOOM_GIT_PUSH_TOKEN";

/// The credential helper: a shell function that answers git with the token from [`TOKEN_ENV`].
const HELPER: &str =
    "!f() { echo username=x-access-token; echo \"password=$LOOM_GIT_PUSH_TOKEN\"; }; f";

/// A remote git host and the token Loom uses for it.
#[derive(Clone)]
pub struct Remote {
    token_var: Option<String>,
    source: EnvSource,
}

impl std::fmt::Debug for Remote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Remote")
            .field("token_var", &self.token_var)
            .finish_non_exhaustive()
    }
}

impl Remote {
    /// A remote that git reaches with the credentials it already has (a local path, or a helper
    /// the machine is set up with).
    #[must_use]
    pub fn ambient() -> Self {
        Self {
            token_var: None,
            source: Arc::new(|name| std::env::var(name).ok()),
        }
    }

    /// A remote that Loom signs in to with the token in the environment variable `var`, read on
    /// every call.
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

    /// The environment git gets, and the token to scrub from its messages.
    fn env(&self) -> Result<Credentials, StepError> {
        let Some(var) = &self.token_var else {
            return Ok((Vec::new(), None));
        };
        let token = (self.source)(var)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| StepError::MissingToken { var: var.clone() })?;
        let count: usize = std::env::var("GIT_CONFIG_COUNT")
            .ok()
            .and_then(|c| c.parse().ok())
            .unwrap_or(0);
        let env = vec![
            ("GIT_CONFIG_COUNT".to_owned(), (count + 2).to_string()),
            (
                format!("GIT_CONFIG_KEY_{count}"),
                "credential.helper".into(),
            ),
            (format!("GIT_CONFIG_VALUE_{count}"), String::new()),
            (
                format!("GIT_CONFIG_KEY_{}", count + 1),
                "credential.helper".into(),
            ),
            (format!("GIT_CONFIG_VALUE_{}", count + 1), HELPER.into()),
            (TOKEN_ENV.to_owned(), token.clone()),
        ];
        Ok((env, Some(token)))
    }

    /// Runs `git <args>` against a remote with this remote's credentials.
    async fn git(&self, cwd: Option<&Path>, args: &[&str]) -> Result<String, StepError> {
        let (env, token) = self.env()?;
        let os: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        git::run_network_env(cwd, &os, FETCH_LIMIT, &env)
            .await
            .map_err(|e| stale_or(scrub(e, token.as_deref()), args))
    }

    /// Pushes the commit `sha` of the clone `work` to the branch `branch` of the repository at
    /// `url`, which is Loom's own configuration, never the clone's.
    ///
    /// The clone belongs to the worker: its hooks, `pushurl`, `insteadOf` rewrites and the rest of
    /// its configuration are the worker's to set. So the push does not run in it. The commit is
    /// fetched from the clone into a scratch repository of Loom's, with no credential in
    /// git's environment, and pushed from there to `url` with the credential.
    ///
    /// # Errors
    /// [`StepError`] when git fails.
    pub async fn push(
        &self,
        work: &Path,
        url: &str,
        sha: &str,
        branch: &str,
    ) -> Result<(), StepError> {
        guard(url)?;
        // A clone with alternates borrows objects from a place its worker names; `upload-pack`
        // would then run `core.alternateRefsCommand` from the clone's configuration. Refused.
        if work.join(".git/objects/info/alternates").exists() {
            return Err(StepError::UntrustedClone {
                work: work.display().to_string(),
                reason: "it borrows objects from another repository (objects/info/alternates)"
                    .to_owned(),
            });
        }
        let scratch =
            tempfile::tempdir().map_err(StepError::io("cannot make a scratch directory"))?;
        let cwd = Some(scratch.path());
        git::run_str(cwd, &["init", "-q"]).await?;
        let from = work.display().to_string();
        // Only the objects are taken, with no credential and nothing the clone configures run: the
        // call is isolated from Loom's environment and its `-c` overrides beat the clone's config.
        let words = [
            "fetch",
            "-q",
            "--no-tags",
            "--no-recurse-submodules",
            &from,
            sha,
        ];
        let fetch: Vec<&OsStr> = words.iter().map(OsStr::new).collect();
        git::run_isolated(cwd, &fetch, FETCH_LIMIT).await?;
        let spec = format!("{sha}:refs/heads/{branch}");
        self.git(cwd, &["push", "-q", url, &spec]).await.map(drop)
    }

    /// The commit the branch `branch` of the repository at `url` points at; `None` when it has no
    /// such branch.
    ///
    /// # Errors
    /// [`StepError`] when git fails.
    pub async fn tip(&self, url: &str, branch: &str) -> Result<Option<String>, StepError> {
        guard(url)?;
        let reference = format!("refs/heads/{branch}");
        let out = self.git(None, &["ls-remote", url, &reference]).await?;
        Ok(out
            .lines()
            .find_map(|l| l.split_whitespace().next())
            .map(str::to_owned))
    }

    /// Makes `scratch` a repository that holds the branch `branch` of `url` and the commit
    /// `wanted`, so that [`Remote::force_branch`] can push `wanted` from it.
    ///
    /// # Errors
    /// [`StepError`] when git fails or `wanted` is not on the remote.
    pub async fn fetch_into(
        &self,
        scratch: &Path,
        url: &str,
        branch: &str,
        wanted: &str,
    ) -> Result<(), StepError> {
        guard(url)?;
        self.git(Some(scratch), &["init", "-q"]).await?;
        let reference = format!("refs/heads/{branch}");
        self.git(Some(scratch), &["fetch", "-q", url, &reference])
            .await?;
        let object = format!("{wanted}^{{commit}}");
        let present = self
            .git(Some(scratch), &["cat-file", "-e", &object])
            .await
            .is_ok();
        if !present {
            self.git(Some(scratch), &["fetch", "-q", url, wanted])
                .await?;
        }
        Ok(())
    }

    /// Deletes the branch `branch` of `url`, but only when it is still at `expected`. `scratch` is
    /// an empty directory that becomes a repository for the push.
    ///
    /// # Errors
    /// [`StepError::StaleBranch`] when the branch is not at `expected`; [`StepError`] when git
    /// fails.
    pub async fn delete_branch(
        &self,
        scratch: &Path,
        url: &str,
        branch: &str,
        expected: &str,
    ) -> Result<(), StepError> {
        self.git(Some(scratch), &["init", "-q"]).await?;
        self.force_branch(scratch, url, branch, None, expected)
            .await
    }

    /// Sets the branch `branch` of `url` to `to` (`None` deletes it), but only when it is still at
    /// `expected`: `git push --force-with-lease`. `scratch` is a repository that holds `to`.
    ///
    /// # Errors
    /// [`StepError::StaleBranch`] when the branch is not at `expected`; [`StepError`] when git
    /// fails.
    pub async fn force_branch(
        &self,
        scratch: &Path,
        url: &str,
        branch: &str,
        to: Option<&str>,
        expected: &str,
    ) -> Result<(), StepError> {
        guard(url)?;
        let lease = format!("--force-with-lease={branch}:{expected}");
        let spec = format!("{}:refs/heads/{branch}", to.unwrap_or_default());
        self.git(Some(scratch), &["push", "-q", &lease, url, &spec])
            .await
            .map(drop)
    }
}

/// A URL that git would read as an option is refused.
fn guard(url: &str) -> Result<(), StepError> {
    if url.is_empty() || url.starts_with('-') {
        return Err(StepError::Plan(format!("invalid repository url {url:?}")));
    }
    Ok(())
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

/// A push git refused because of `--force-with-lease` is a [`StepError::StaleBranch`].
fn stale_or(error: GitError, args: &[&str]) -> StepError {
    if let GitError::Failed { stderr, .. } = &error
        && stderr.contains("stale info")
    {
        let branch = args
            .iter()
            .find_map(|a| a.strip_prefix("--force-with-lease="))
            .and_then(|lease| lease.split(':').next())
            .unwrap_or_default();
        return StepError::StaleBranch {
            branch: branch.to_owned(),
            detail: stderr.clone(),
        };
    }
    StepError::Git(error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_token_is_an_error_that_names_the_variable() {
        let remote = Remote::with_token_var("T").with_env_source(|_| None);
        assert!(matches!(
            remote.env(),
            Err(StepError::MissingToken { var }) if var == "T"
        ));
    }

    #[test]
    fn the_token_goes_into_the_environment_and_never_into_an_argument() -> Result<(), StepError> {
        let remote = Remote::with_token_var("T").with_env_source(|_| Some("s3cret".into()));
        let (env, token) = remote.env()?;
        assert_eq!(token.as_deref(), Some("s3cret"));
        assert!(env.iter().any(|(k, v)| k == TOKEN_ENV && v == "s3cret"));
        assert!(
            env.iter()
                .filter(|(k, _)| k.starts_with("GIT_CONFIG_"))
                .all(|(_, v)| !v.contains("s3cret"))
        );
        let (ambient, none) = Remote::ambient().env()?;
        assert_eq!((ambient.len(), none), (0, None));
        Ok(())
    }

    #[test]
    fn urls_that_look_like_options_are_refused() {
        assert!(guard("--upload-pack=x").is_err());
        assert!(guard("").is_err());
        assert!(guard("/tmp/repo.git").is_ok());
    }
}
