//! GitHub's error answers and `reqwest`'s errors as [`GithubError`]s.

use std::error::Error as _;

use serde::Deserialize;

use crate::ports::GithubError;

/// GitHub's error body: `{"message": ..., "documentation_url": ...}`.
#[derive(Deserialize)]
struct ErrorBody {
    message: String,
}

/// The error answer `response`: its status, and GitHub's message (or the body, or the status's
/// reason when there is none).
pub(super) async fn api_error(response: reqwest::Response) -> GithubError {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    let message = match serde_json::from_str::<ErrorBody>(&text) {
        Ok(body) => body.message,
        Err(_) if !text.trim().is_empty() => text.trim().to_owned(),
        Err(_) => status.canonical_reason().unwrap_or("no reason").to_owned(),
    };
    GithubError::Api {
        status: status.as_u16(),
        message,
    }
}

/// A call that got no usable answer: no connection, a timeout, a body that doesn't parse. The
/// message holds the whole chain of causes.
pub(super) fn transport(error: &reqwest::Error) -> GithubError {
    let mut message = error.to_string();
    let mut cause = error.source();
    while let Some(inner) = cause {
        message.push_str(": ");
        message.push_str(&inner.to_string());
        cause = inner.source();
    }
    GithubError::Transport { message }
}
