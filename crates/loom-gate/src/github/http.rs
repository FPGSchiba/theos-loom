//! The HTTP side: the `reqwest` client (rustls on `ring`, the platform's root certificates) and
//! the calls with GitHub's headers, as the App or as a repository's installation.

use std::time::Duration;

use reqwest::{RequestBuilder, header};
use serde::Serialize;
use serde::de::DeserializeOwned;

use super::app::AppClient;
use super::error::{api_error, transport};
use crate::ports::GithubError;
use crate::repo::RepoId;

/// How long one call may take.
const TIMEOUT: Duration = Duration::from_secs(30);
/// The REST API version the calls are written against.
const API_VERSION: &str = "2022-11-28";

/// The HTTP client: rustls with the `ring` provider (never aws-lc-rs, P06 risk 2) and the
/// platform's root certificates (reqwest's `rustls-tls-native-roots`).
pub(super) fn client() -> Result<reqwest::Client, GithubError> {
    reqwest::Client::builder()
        .use_rustls_tls()
        .user_agent(concat!("loom-gate/", env!("CARGO_PKG_VERSION")))
        .timeout(TIMEOUT)
        .build()
        .map_err(|error| transport(&error))
}

impl AppClient {
    /// The URL of `route` (which starts with `/`).
    pub(super) fn url(&self, route: &str) -> String {
        format!("{}{route}", self.api_base)
    }

    /// Sends `request` with GitHub's headers and `bearer` as the credential, and reads the
    /// answer as `T`.
    pub(super) async fn send<T: DeserializeOwned>(
        &self,
        request: RequestBuilder,
        bearer: &str,
    ) -> Result<T, GithubError> {
        let response = request
            .bearer_auth(bearer)
            .header(header::ACCEPT, "application/vnd.github+json")
            .header("X-GitHub-Api-Version", API_VERSION)
            .send()
            .await
            .map_err(|error| transport(&error))?;
        if !response.status().is_success() {
            return Err(api_error(response).await);
        }
        response.json().await.map_err(|error| transport(&error))
    }

    /// `GET route` with `query` as `repo`'s installation.
    pub(super) async fn get_json<T: DeserializeOwned, Q: Serialize + ?Sized>(
        &self,
        repo: &RepoId,
        route: &str,
        query: &Q,
    ) -> Result<T, GithubError> {
        let token = self.token(repo).await?;
        let answer = self
            .send(self.http.get(self.url(route)).query(query), &token)
            .await;
        self.forget_on_401(repo, answer).await
    }

    /// `GET route` as `repo`'s installation; `None` when GitHub answers 404.
    pub(super) async fn get_optional<T: DeserializeOwned>(
        &self,
        repo: &RepoId,
        route: &str,
    ) -> Result<Option<T>, GithubError> {
        match self.get_json(repo, route, &()).await {
            Ok(found) => Ok(Some(found)),
            Err(GithubError::Api { status: 404, .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// `POST route` with the JSON `body` as `repo`'s installation.
    pub(super) async fn post_json<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        repo: &RepoId,
        route: &str,
        body: &B,
    ) -> Result<T, GithubError> {
        let token = self.token(repo).await?;
        let answer = self
            .send(self.http.post(self.url(route)).json(body), &token)
            .await;
        self.forget_on_401(repo, answer).await
    }

    /// `answer`, after forgetting `repo`'s token when GitHub refused it.
    async fn forget_on_401<T>(
        &self,
        repo: &RepoId,
        answer: Result<T, GithubError>,
    ) -> Result<T, GithubError> {
        if matches!(answer, Err(GithubError::Api { status: 401, .. })) {
            self.forget(repo).await;
        }
        answer
    }
}
