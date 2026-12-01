//! Posting a check run as the App (`POST /repos/{o}/{r}/check-runs`, spec §5.10).

use serde::Serialize;
use serde::de::IgnoredAny;

use super::app::AppClient;
use crate::ports::{CheckRunPost, GithubError};
use crate::repo::RepoId;

/// The body GitHub takes: a completed run with its conclusion, title and summary.
#[derive(Serialize)]
struct NewCheckRun<'a> {
    name: &'a str,
    head_sha: &'a str,
    status: &'static str,
    conclusion: &'static str,
    output: Output<'a>,
}

#[derive(Serialize)]
struct Output<'a> {
    title: &'a str,
    summary: &'a str,
}

impl AppClient {
    /// Posts `check` on `repo` as a completed run: `success`, or `failure`.
    pub(super) async fn post_check_run(
        &self,
        repo: &RepoId,
        check: &CheckRunPost,
    ) -> Result<(), GithubError> {
        let route = format!("/repos/{}/{}/check-runs", repo.owner, repo.name);
        let body = NewCheckRun {
            name: &check.name,
            head_sha: &check.head_sha,
            status: "completed",
            conclusion: if check.success { "success" } else { "failure" },
            output: Output {
                title: &check.title,
                summary: &check.summary,
            },
        };
        let _created: IgnoredAny = self.post_json(repo, &route, &body).await?;
        tracing::info!(%repo, name = %check.name, head_sha = %check.head_sha, success = check.success, "posted a check run");
        Ok(())
    }
}
