//! The Loom GitHub App client (spec §5.10, decision 0039): GitHub's REST API over `reqwest`
//! (rustls on `ring`), authenticated as the App with a `jsonwebtoken` JWT and an installation
//! token per repository.
//!
//! [`AppClient`] implements the GitHub ports: [`GithubReader`] (repository settings, the
//! protection of a branch, the check runs on a commit, a pull request) and [`CheckPoster`] (a
//! check run such as `loom-contract`). Setting the App up is described in the crate's README,
//! "Setting up the Loom GitHub App".

mod app;
mod auth;
mod checks;
mod error;
mod facts;
mod http;
mod protection;

pub use app::{APP_ID_VAR, AppClient, AppConfig, KEY_FILE_VAR};

use crate::ports::{
    BoxFuture, CheckPoster, CheckRunPost, GithubError, GithubFacts, GithubReader, PullRequestFacts,
};
use crate::repo::RepoId;

impl GithubReader for AppClient {
    fn repo_facts<'a>(
        &'a self,
        repo: &'a RepoId,
        branch: &'a str,
        head_sha: &'a str,
    ) -> BoxFuture<'a, Result<GithubFacts, GithubError>> {
        Box::pin(self.read_repo_facts(repo, branch, head_sha))
    }

    fn pull_request<'a>(
        &'a self,
        repo: &'a RepoId,
        number: u64,
    ) -> BoxFuture<'a, Result<PullRequestFacts, GithubError>> {
        Box::pin(self.read_pull_request(repo, number))
    }
}

impl CheckPoster for AppClient {
    fn post<'a>(
        &'a self,
        repo: &'a RepoId,
        check: &'a CheckRunPost,
    ) -> BoxFuture<'a, Result<(), GithubError>> {
        Box::pin(self.post_check_run(repo, check))
    }
}
