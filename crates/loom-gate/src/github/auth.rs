//! Authenticating as the App: its JWT, the installation of each repository and the
//! installation's token, kept until shortly before it expires.

use std::collections::HashMap;
use std::fmt;

use jsonwebtoken::{Algorithm, Header};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::sync::Mutex;

use super::app::{AppClient, not_a_key};
use crate::ports::GithubError;
use crate::repo::RepoId;

/// How far back the JWT's issue time is set, against clock drift (GitHub's advice).
const JWT_BACKDATE_SECS: i64 = 60;
/// How long a JWT is valid; GitHub allows at most ten minutes.
const JWT_LIFETIME_SECS: i64 = 9 * 60;
/// An installation token this close to its expiry is renewed instead of used.
const TOKEN_MARGIN_SECS: i64 = 60;

/// The installation of each repository asked about, with its token.
#[derive(Default)]
pub(super) struct Installations(Mutex<HashMap<RepoId, Installation>>);

struct Installation {
    id: u64,
    token: Option<Token>,
}

/// An installation token. Its `Debug` never shows the secret.
struct Token {
    secret: String,
    expires_at: OffsetDateTime,
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Token")
            .field("expires_at", &self.expires_at)
            .finish_non_exhaustive()
    }
}

/// The JWT's claims: issued at, expires at, issued by the App.
#[derive(Serialize)]
struct Claims {
    iat: i64,
    exp: i64,
    iss: String,
}

/// What this client reads of `GET /repos/{owner}/{repo}/installation`.
#[derive(Deserialize)]
struct InstallationRef {
    id: u64,
}

/// What this client reads of `POST /app/installations/{id}/access_tokens`.
#[derive(Deserialize)]
struct AccessToken {
    token: String,
    expires_at: String,
}

impl AppClient {
    /// A JWT that authenticates as the App for a few minutes.
    pub(super) fn jwt(&self) -> Result<String, GithubError> {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let claims = Claims {
            iat: now - JWT_BACKDATE_SECS,
            exp: now + JWT_LIFETIME_SECS,
            iss: self.app_id.to_string(),
        };
        jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &self.key)
            .map_err(|_| not_a_key(&self.key_file))
    }

    /// A valid installation token for `repo`: the kept one, or a new one.
    pub(super) async fn token(&self, repo: &RepoId) -> Result<String, GithubError> {
        let mut installations = self.installations.0.lock().await;
        let id = if let Some(known) = installations.get(repo) {
            known.id
        } else {
            self.installation_id(repo).await?
        };
        let installation = installations
            .entry(repo.clone())
            .or_insert(Installation { id, token: None });
        let now = OffsetDateTime::now_utc();
        if let Some(token) = &installation.token
            && (token.expires_at - now).whole_seconds() > TOKEN_MARGIN_SECS
        {
            return Ok(token.secret.clone());
        }
        let token = match self.new_token(installation.id).await {
            Ok(token) => token,
            Err(error) => {
                // A reinstalled App or a removed installation: look it up again next time.
                if matches!(
                    error,
                    GithubError::Api {
                        status: 401 | 404,
                        ..
                    }
                ) {
                    installations.remove(repo);
                }
                return Err(error);
            }
        };
        let secret = token.secret.clone();
        tracing::debug!(%repo, installation = installation.id, expires_at = %token.expires_at, "got an installation token");
        installation.token = Some(token);
        Ok(secret)
    }

    /// Forgets `repo`'s installation and token, after GitHub refused the token (401): the next
    /// call looks both up again, so a revoked token or a reinstall needs no restart.
    pub(super) async fn forget(&self, repo: &RepoId) {
        self.installations.0.lock().await.remove(repo);
    }

    /// The id of the App's installation on `repo`.
    async fn installation_id(&self, repo: &RepoId) -> Result<u64, GithubError> {
        let jwt = self.jwt()?;
        let route = format!("/repos/{}/{}/installation", repo.owner, repo.name);
        let found: InstallationRef = self
            .send(self.http.get(self.url(&route)), &jwt)
            .await
            .map_err(|error| match error {
                GithubError::Api { status: 404, .. } => {
                    GithubError::NotInstalled { repo: repo.clone() }
                }
                other => other,
            })?;
        tracing::debug!(%repo, installation = found.id, "found the Loom App's installation");
        Ok(found.id)
    }

    /// A new token of installation `id`.
    async fn new_token(&self, id: u64) -> Result<Token, GithubError> {
        let jwt = self.jwt()?;
        let route = format!("/app/installations/{id}/access_tokens");
        let answer: AccessToken = self.send(self.http.post(self.url(&route)), &jwt).await?;
        let expires_at = OffsetDateTime::parse(&answer.expires_at, &Rfc3339).map_err(|error| {
            GithubError::Transport {
                message: format!(
                    "the installation token's expiry `{}` is not a time: {error}",
                    answer.expires_at
                ),
            }
        })?;
        Ok(Token {
            secret: answer.token,
            expires_at,
        })
    }
}
