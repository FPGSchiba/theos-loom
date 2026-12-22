//! Loom's own git operations against a remote (T5): pushing a run's work, and the lookups and
//! lease-guarded rewrites a retry needs.
//!
//! Everything goes through the `git` CLI, in `loom_run::git`'s network runner. A token is never an
//! argument: [`Remote`] hands git a credential helper through the environment that reads the
//! token from a variable of git's own environment, and scrubs the token from what git says.

use std::ffi::OsStr;
use std::path::Path;

use loom_run::clone_git;
use loom_run::git::{self, FETCH_LIMIT, GitError};

use super::StepError;
use crate::git_auth::{AuthError, GitAuth};

/// A remote git host and the token Loom uses for it.
#[derive(Clone, Debug)]
pub struct Remote {
    auth: GitAuth,
}

impl Remote {
    /// A remote that git reaches with the credentials it already has (a local path, or a helper
    /// the machine is set up with).
    #[must_use]
    pub fn ambient() -> Self {
        Self {
            auth: GitAuth::ambient(),
        }
    }

    /// A remote that Loom signs in to with the token in the environment variable `var`, read on
    /// every call.
    #[must_use]
    pub fn with_token_var(var: impl Into<String>) -> Self {
        Self {
            auth: GitAuth::with_token_var(var),
        }
    }

    /// Reads variables through `source` instead of the process environment (tests).
    #[must_use]
    pub fn with_env_source(
        mut self,
        source: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.auth = self.auth.with_env_source(source);
        self
    }

    /// Runs `git <args>` against a remote with this remote's credentials.
    async fn git(&self, cwd: Option<&Path>, args: &[&str]) -> Result<String, StepError> {
        let os: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        self.auth
            .network(cwd, &os, FETCH_LIMIT)
            .await
            .map_err(|e| match e {
                AuthError::MissingToken { var } => StepError::MissingToken { var },
                AuthError::Git(e) => stale_or(e, args),
            })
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
        // The clone is the worker's: Loom's own isolated git takes the commit from it (no
        // credential in git's environment, nothing the clone configures runs), and refuses a
        // clone that cannot be made harmless.
        let scratch =
            tempfile::tempdir().map_err(StepError::io("cannot make a scratch directory"))?;
        let cwd = Some(scratch.path());
        git::run_str(cwd, &["init", "-q"]).await?;
        let (into, from, sha_owned) = (
            scratch.path().to_path_buf(),
            work.to_path_buf(),
            sha.to_owned(),
        );
        tokio::task::spawn_blocking(move || clone_git::fetch_from(&into, &from, &sha_owned))
            .await
            .map_err(|e| StepError::Plan(e.to_string()))??;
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

    #[tokio::test]
    async fn a_missing_token_is_an_error_that_names_the_variable() {
        let remote = Remote::with_token_var("T").with_env_source(|_| None);
        let result = remote.tip("/nowhere.git", "main").await;
        assert!(matches!(result, Err(StepError::MissingToken { var }) if var == "T"));
    }

    #[test]
    fn urls_that_look_like_options_are_refused() {
        assert!(guard("--upload-pack=x").is_err());
        assert!(guard("").is_err());
        assert!(guard("/tmp/repo.git").is_ok());
    }
}
