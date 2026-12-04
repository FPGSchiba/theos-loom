//! Fakes of the ports, for tests (behind the `testing` feature).
//!
//! Facts come from the `github.toml` and `pr.toml` files of the fixture repos; the fakes answer
//! from them and record what they are asked to post.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use loom_core::run::RunId;

use crate::ports::{
    ApprovalLookup, BoxFuture, CheckPoster, CheckRunPost, GithubError, GithubFacts, GithubReader,
    PortError, PullRequestFacts, RunLookup, RunRecord,
};
use crate::repo::RepoId;

/// A fake GitHub: fixed facts and pull requests, and a record of the check runs posted.
#[derive(Debug, Default)]
pub struct FakeGithub {
    facts: Option<GithubFacts>,
    prs: HashMap<u64, PullRequestFacts>,
    failure: Option<GithubError>,
    posted: Mutex<Vec<(RepoId, CheckRunPost)>>,
}

impl FakeGithub {
    /// A fake that answers `facts` for every repository.
    #[must_use]
    pub fn with_facts(facts: GithubFacts) -> Self {
        Self {
            facts: Some(facts),
            ..Self::default()
        }
    }

    /// A fake with the facts of the text of a `github.toml`.
    ///
    /// # Errors
    /// The parse error, as text.
    pub fn from_facts_toml(text: &str) -> Result<Self, String> {
        let facts = toml::from_str(text).map_err(|e| format!("github.toml: {e}"))?;
        Ok(Self::with_facts(facts))
    }

    /// Adds a pull request, answered by its number.
    #[must_use]
    pub fn with_pr(mut self, pr: PullRequestFacts) -> Self {
        self.prs.insert(pr.number, pr);
        self
    }

    /// Adds the pull request in the text of a `pr.toml`.
    ///
    /// # Errors
    /// The parse error, as text.
    pub fn with_pr_toml(self, text: &str) -> Result<Self, String> {
        let pr = toml::from_str(text).map_err(|e| format!("pr.toml: {e}"))?;
        Ok(self.with_pr(pr))
    }

    /// Makes every call fail with `error`.
    #[must_use]
    pub fn failing(mut self, error: GithubError) -> Self {
        self.failure = Some(error);
        self
    }

    /// The check runs posted so far, in order.
    #[must_use]
    pub fn posted(&self) -> Vec<(RepoId, CheckRunPost)> {
        self.posted.lock().map(|p| p.clone()).unwrap_or_default()
    }

    fn fail(&self) -> Result<(), GithubError> {
        self.failure.clone().map_or(Ok(()), Err)
    }
}

impl GithubReader for FakeGithub {
    fn repo_facts<'a>(
        &'a self,
        _repo: &'a RepoId,
        _branch: &'a str,
        _head_sha: &'a str,
    ) -> BoxFuture<'a, Result<GithubFacts, GithubError>> {
        Box::pin(async move {
            self.fail()?;
            self.facts
                .clone()
                .ok_or_else(|| GithubError::Fake("no facts were given".to_owned()))
        })
    }

    fn pull_request<'a>(
        &'a self,
        _repo: &'a RepoId,
        number: u64,
    ) -> BoxFuture<'a, Result<PullRequestFacts, GithubError>> {
        Box::pin(async move {
            self.fail()?;
            self.prs.get(&number).cloned().ok_or(GithubError::Api {
                status: 404,
                message: format!("pull request {number} not found"),
            })
        })
    }
}

impl CheckPoster for FakeGithub {
    fn post<'a>(
        &'a self,
        repo: &'a RepoId,
        check: &'a CheckRunPost,
    ) -> BoxFuture<'a, Result<(), GithubError>> {
        Box::pin(async move {
            self.fail()?;
            self.posted
                .lock()
                .map_err(|_| GithubError::Fake("the record is poisoned".to_owned()))?
                .push((repo.clone(), check.clone()));
            Ok(())
        })
    }
}

/// A fake of Loom's run records: the run behind each pull request number.
#[derive(Debug, Default)]
pub struct FakeRuns {
    runs: HashMap<u64, RunRecord>,
    failure: Option<PortError>,
}

impl FakeRuns {
    /// No pull request has a run: all are Jann's.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// Pull request `pr` is the PR of story `story`, worked on by `runs`.
    #[must_use]
    pub fn with_run(mut self, pr: u64, story: &str, runs: &[RunId]) -> Self {
        self.runs.insert(
            pr,
            RunRecord {
                story: story.to_owned(),
                runs: runs.to_vec(),
            },
        );
        self
    }

    /// Makes every lookup fail with `error`.
    #[must_use]
    pub fn failing(mut self, error: PortError) -> Self {
        self.failure = Some(error);
        self
    }
}

impl RunLookup for FakeRuns {
    fn run_for_pr<'a>(
        &'a self,
        _repo: &'a RepoId,
        pr: u64,
    ) -> BoxFuture<'a, Result<Option<RunRecord>, PortError>> {
        Box::pin(async move {
            match &self.failure {
                Some(error) => Err(error.clone()),
                None => Ok(self.runs.get(&pr).cloned()),
            }
        })
    }
}

/// A fake of Jann's approvals: the (pull request, head) pairs he approved.
#[derive(Debug, Default)]
pub struct FakeApprovals {
    approved: HashSet<(u64, String)>,
    failure: Option<PortError>,
}

impl FakeApprovals {
    /// Nothing is approved.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// Jann approved `head_sha` of pull request `pr`; other heads stay unapproved.
    #[must_use]
    pub fn with_approval(mut self, pr: u64, head_sha: &str) -> Self {
        self.approved.insert((pr, head_sha.to_owned()));
        self
    }

    /// Makes every lookup fail with `error`.
    #[must_use]
    pub fn failing(mut self, error: PortError) -> Self {
        self.failure = Some(error);
        self
    }
}

impl ApprovalLookup for FakeApprovals {
    fn approved<'a>(
        &'a self,
        _repo: &'a RepoId,
        pr: u64,
        head_sha: &'a str,
    ) -> BoxFuture<'a, Result<bool, PortError>> {
        Box::pin(async move {
            match &self.failure {
                Some(error) => Err(error.clone()),
                None => Ok(self.approved.contains(&(pr, head_sha.to_owned()))),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FACTS: &str = r"
        [settings]
        allow_squash_merge = true
        allow_merge_commit = false
        allow_rebase_merge = false
        [protection]
        exists = true
        required_checks = []
        strict = true
        pull_request_required = true
        force_push_blocked = true
        deletion_blocked = true
        linear_history = true
        bypass_possible = false
    ";

    const PR: &str = r#"
        number = 7
        title = "feat: x"
        body = ""
        base_ref = "main"
        base_sha = "aaa"
        head_sha = "bbb"
    "#;

    fn repo() -> RepoId {
        RepoId {
            owner: "o".to_owned(),
            name: "n".to_owned(),
        }
    }

    #[tokio::test]
    async fn github_answers_from_its_facts_and_records_posts() {
        let github = FakeGithub::from_facts_toml(FACTS)
            .and_then(|g| g.with_pr_toml(PR))
            .expect("fixtures parse");
        let facts = github
            .repo_facts(&repo(), "main", "bbb")
            .await
            .expect("facts");
        assert!(facts.protection.strict && facts.check_runs.is_empty());
        assert_eq!(
            github.pull_request(&repo(), 7).await.expect("pr").head_sha,
            "bbb"
        );
        assert!(matches!(
            github.pull_request(&repo(), 8).await,
            Err(GithubError::Api { status: 404, .. })
        ));

        let check = CheckRunPost {
            name: "loom-contract".to_owned(),
            head_sha: "bbb".to_owned(),
            success: true,
            title: "ok".to_owned(),
            summary: String::new(),
        };
        github.post(&repo(), &check).await.expect("post");
        assert_eq!(github.posted(), [(repo(), check)]);
    }

    #[tokio::test]
    async fn github_can_be_told_to_fail_and_lacks_facts_by_default() {
        let failing = FakeGithub::default().failing(GithubError::NotInstalled { repo: repo() });
        assert!(matches!(
            failing.repo_facts(&repo(), "main", "x").await,
            Err(GithubError::NotInstalled { .. })
        ));
        assert!(matches!(
            FakeGithub::default().repo_facts(&repo(), "main", "x").await,
            Err(GithubError::Fake(_))
        ));
        assert!(FakeGithub::from_facts_toml("nonsense = ").is_err());
    }

    #[tokio::test]
    async fn runs_and_approvals_answer_per_pull_request_and_head() {
        let runs = FakeRuns::none().with_run(3, "ED-12", &[RunId::new()]);
        assert_eq!(
            runs.run_for_pr(&repo(), 3)
                .await
                .expect("lookup")
                .map(|r| r.story),
            Some("ED-12".to_owned())
        );
        assert_eq!(runs.run_for_pr(&repo(), 4).await.expect("lookup"), None);

        let approvals = FakeApprovals::none().with_approval(3, "head-1");
        assert!(
            approvals
                .approved(&repo(), 3, "head-1")
                .await
                .expect("lookup")
        );
        assert!(
            !approvals
                .approved(&repo(), 3, "head-2")
                .await
                .expect("lookup")
        );

        let broken = PortError::Fake("down".to_owned());
        assert!(
            FakeRuns::none()
                .failing(broken.clone())
                .run_for_pr(&repo(), 1)
                .await
                .is_err()
        );
        assert!(
            FakeApprovals::none()
                .failing(broken)
                .approved(&repo(), 1, "x")
                .await
                .is_err()
        );
    }
}
