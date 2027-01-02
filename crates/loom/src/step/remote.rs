//! Loom's own git operations against a remote (T5): pushing a run's work, and the lookups and
//! lease-guarded rewrites a retry needs.
//!
//! Everything goes through the `git` CLI, in `loom_run::git`'s network runner. A token is never an
//! argument: [`Remote`] hands git a credential helper through the environment that reads the
//! token from a variable of git's own environment, and scrubs the token from what git says.
//!
//! Every push goes from Loom's own inspection repository of the repository (`crate::inspect`),
//! never from a worker's clone (decision 0058): a run's work is pushed from its refs there, within
//! the role's limits ([`InspectRepo::push`], H4), and a retry's lease-guarded reset fetches the
//! commit it resets to from the remote into that repository and pushes it from there.

use std::ffi::OsStr;
use std::time::Duration;

use loom_run::git::{FETCH_LIMIT, GitError};

use super::StepError;
use crate::git_auth::{AuthError, GitAuth};
use crate::inspect::{InspectError, InspectRepo, PushLimits};

/// How long the question whether a repository answers may take. It is asked after a failure, which may
/// have waited long already.
const QUESTION_LIMIT: Duration = Duration::from_secs(20);

/// A remote git host and the token Loom uses for it.
#[derive(Clone, Debug)]
pub struct Remote {
    auth: GitAuth,
    question_limit: Duration,
}

impl Remote {
    /// A remote that git reaches with the credentials it already has (a local path, or a helper
    /// the machine is set up with).
    #[must_use]
    pub fn ambient() -> Self {
        Self::signed_in(GitAuth::ambient())
    }

    /// A remote that Loom signs in to with the token in the environment variable `var`, read on
    /// every call.
    #[must_use]
    pub fn with_token_var(var: impl Into<String>) -> Self {
        Self::signed_in(GitAuth::with_token_var(var))
    }

    /// A remote that Loom signs in to as `auth` says.
    #[must_use]
    pub fn signed_in(auth: GitAuth) -> Self {
        Self {
            auth,
            question_limit: QUESTION_LIMIT,
        }
    }

    /// Waits at most `limit` for the answer to [`Remote::reachable`] instead of 20 seconds (tests).
    #[must_use]
    pub fn with_question_limit(mut self, limit: Duration) -> Self {
        self.question_limit = limit;
        self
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
    async fn git(&self, args: &[&OsStr]) -> Result<String, StepError> {
        self.auth
            .network(None, args, FETCH_LIMIT)
            .await
            .map_err(of_auth)
    }

    /// Runs `git --git-dir <repo> <args>` against a remote with this remote's credentials.
    async fn git_in(&self, repo: &InspectRepo, args: &[&str]) -> Result<String, StepError> {
        let mut all: Vec<&OsStr> = vec![OsStr::new("--git-dir"), repo.path().as_os_str()];
        all.extend(args.iter().map(OsStr::new));
        self.git(&all).await
    }

    /// Pushes `rev` of the inspection repository `repo` (a run's [`crate::inspect::head_ref`], or
    /// Loom's commit on it) to the branch `branch` of the repository at `url`, which is Loom's own
    /// configuration, never the clone's. The push is checked against `limits` first (H4); returns
    /// the paths it changes against the base. With a `lease` it may replace the branch, but only
    /// while that is at this commit (an empty lease: while it does not exist).
    ///
    /// # Errors
    /// [`StepError::StaleBranch`] when the branch is not where the lease says;
    /// [`StepError::Inspect`] with [`InspectError::Refused`] when `rev` is not within `limits`;
    /// [`StepError`] when git fails or the token is missing.
    pub async fn push(
        &self,
        repo: &InspectRepo,
        url: &str,
        rev: &str,
        branch: &str,
        limits: &PushLimits<'_>,
        lease: Option<&str>,
    ) -> Result<Vec<String>, StepError> {
        repo.push(url, rev, branch, limits, lease, &self.auth)
            .await
            .map_err(|e| of_inspect(e, branch))
    }

    /// The commit the branch `branch` of the repository at `url` points at; `None` when it has no
    /// such branch.
    ///
    /// # Errors
    /// [`StepError`] when git fails.
    pub async fn tip(&self, url: &str, branch: &str) -> Result<Option<String>, StepError> {
        guard(url)?;
        self.auth.tip(None, url, branch).await.map_err(of_auth)
    }

    /// Whether the repository at `url` answers now: `git ls-remote` of its `HEAD`, under a time limit of
    /// its own.
    pub async fn reachable(&self, url: &str) -> bool {
        if guard(url).is_err() {
            return false;
        }
        let args = ["ls-remote", "--", url, "HEAD"].map(OsStr::new);
        let asked = self.auth.network(None, &args, self.question_limit);
        asked.await.is_ok()
    }

    /// Fetches the branch `branch` of `url` and the commit `wanted` into the inspection repository
    /// `repo`, with its fsck and under its lock, so that [`Remote::force_branch`] can push `wanted`
    /// from it. No ref is written: only the objects are kept.
    ///
    /// # Errors
    /// [`StepError`] when git fails or `wanted` is not on the remote.
    pub async fn fetch_into(
        &self,
        repo: &InspectRepo,
        url: &str,
        branch: &str,
        wanted: &str,
    ) -> Result<(), StepError> {
        guard(url)?;
        let _guard = repo.lock().await;
        let reference = format!("refs/heads/{branch}");
        self.fetch(repo, url, &reference).await?;
        let object = format!("{wanted}^{{commit}}");
        let present = self
            .git_in(repo, &["cat-file", "-e", &object])
            .await
            .is_ok();
        if !present {
            self.fetch(repo, url, wanted).await?;
        }
        Ok(())
    }

    /// Fetches the branch `branch` of `url` as it is now into `repo` as `reference`, a ref of
    /// Loom's own, with its fsck and under its lock.
    ///
    /// # Errors
    /// [`StepError`] when git fails or the remote has no such branch.
    pub async fn fetch_as(
        &self,
        repo: &InspectRepo,
        url: &str,
        branch: &str,
        reference: &str,
    ) -> Result<(), StepError> {
        guard(url)?;
        let _guard = repo.lock().await;
        self.fetch(repo, url, &format!("+refs/heads/{branch}:{reference}"))
            .await
    }

    /// Fetches the commit `sha` of `url` into `repo` as `reference`, a ref of Loom's own, with its fsck
    /// and under its lock.
    ///
    /// # Errors
    /// [`StepError`] when git fails or the remote does not give the commit.
    pub async fn fetch_commit(
        &self,
        repo: &InspectRepo,
        url: &str,
        sha: &str,
        reference: &str,
    ) -> Result<(), StepError> {
        guard(url)?;
        let _guard = repo.lock().await;
        self.fetch(repo, url, &format!("+{sha}:{reference}")).await
    }

    /// `git fetch <url> <what>` into `repo`: the objects, and the ref a refspec names.
    async fn fetch(&self, repo: &InspectRepo, url: &str, what: &str) -> Result<(), StepError> {
        let args = [
            "fetch",
            "-q",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-auto-maintenance",
            "--",
            url,
            what,
        ];
        self.git_in(repo, &args).await.map(drop)
    }

    /// Deletes the branch `branch` of `url`, but only when it is still at `expected`; the push
    /// runs in the inspection repository `repo`.
    ///
    /// # Errors
    /// [`StepError::StaleBranch`] when the branch is not at `expected`; [`StepError`] when git
    /// fails.
    pub async fn delete_branch(
        &self,
        repo: &InspectRepo,
        url: &str,
        branch: &str,
        expected: &str,
    ) -> Result<(), StepError> {
        self.force_branch(repo, url, branch, None, expected).await
    }

    /// Sets the branch `branch` of `url` to `to` (`None` deletes it), but only when it is still at
    /// `expected`: `git push --force-with-lease`, from the inspection repository `repo`, which
    /// holds `to` ([`Remote::fetch_into`]).
    ///
    /// `to` is a commit the remote already has (the refined commit, which Loom pushed within its
    /// limits), so no new content leaves Loom here and H4's content check does not apply.
    ///
    /// # Errors
    /// [`StepError::StaleBranch`] when the branch is not at `expected`; [`StepError`] when git
    /// fails.
    pub async fn force_branch(
        &self,
        repo: &InspectRepo,
        url: &str,
        branch: &str,
        to: Option<&str>,
        expected: &str,
    ) -> Result<(), StepError> {
        guard(url)?;
        let lease = format!("--force-with-lease=refs/heads/{branch}:{expected}");
        let spec = format!("{}:refs/heads/{branch}", to.unwrap_or_default());
        self.git_in(repo, &["push", "-q", &lease, url, &spec])
            .await
            .map(drop)
            .map_err(|e| match e {
                StepError::Git(e) => stale_or(e, branch),
                other => other,
            })
    }
}

/// An error of a git that signs in as a step's.
fn of_auth(error: AuthError) -> StepError {
    match error {
        AuthError::MissingToken { var } => StepError::MissingToken { var },
        AuthError::Git(e) => StepError::Git(e),
    }
}

/// An error of the inspection repository as a step's: a missing token and a failing git keep
/// their own variants, and a refused lease on `branch` is a [`StepError::StaleBranch`].
fn of_inspect(error: InspectError, branch: &str) -> StepError {
    match error {
        InspectError::Auth(AuthError::MissingToken { var }) => StepError::MissingToken { var },
        InspectError::Auth(AuthError::Git(e)) | InspectError::Git(e) => stale_or(e, branch),
        other => StepError::Inspect(other),
    }
}

/// A URL that git would read as an option is refused.
fn guard(url: &str) -> Result<(), StepError> {
    if url.is_empty() || url.starts_with('-') {
        return Err(StepError::BadUrl(url.to_owned()));
    }
    Ok(())
}

/// A push git refused because of `--force-with-lease` is a [`StepError::StaleBranch`].
fn stale_or(error: GitError, branch: &str) -> StepError {
    match error {
        GitError::Failed { stderr, .. } if stderr.contains("stale info") => {
            StepError::StaleBranch {
                branch: branch.to_owned(),
                detail: stderr,
            }
        }
        other => StepError::Git(other),
    }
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

    #[test]
    fn an_inspection_error_keeps_the_step_s_own_variants() {
        let missing = of_inspect(
            InspectError::Auth(AuthError::MissingToken { var: "T".into() }),
            "b",
        );
        assert!(matches!(missing, StepError::MissingToken { var } if var == "T"));
        let refused = of_inspect(InspectError::Refused("no".into()), "b");
        assert!(matches!(
            refused,
            StepError::Inspect(InspectError::Refused(why)) if why == "no"
        ));
    }
}
