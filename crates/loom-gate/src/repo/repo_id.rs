//! The identity of a GitHub repository.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// A GitHub repository: `owner/name`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct RepoId {
    /// The owner: a user or an organisation.
    pub owner: String,
    /// The repository's name, without `.git`.
    pub name: String,
}

/// A string that is neither `owner/name` nor a git URL of a repository.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{0}` is not `owner/name` or a git URL of a repository")]
pub struct RepoIdError(String);

impl RepoId {
    /// The repository a git URL names: `https://github.com/o/n(.git)`, `git@github.com:o/n.git`,
    /// `ssh://git@github.com/o/n.git`.
    ///
    /// # Errors
    /// [`RepoIdError`] when the URL does not end in `owner/name`.
    pub fn from_url(url: &str) -> Result<Self, RepoIdError> {
        let path = match url.split_once("://") {
            Some((_, rest)) => rest.split_once('/').map(|(_, path)| path),
            None => url.split_once(':').map(|(_, path)| path),
        };
        path.and_then(|p| p.parse().ok())
            .ok_or_else(|| RepoIdError(url.to_owned()))
    }
}

impl FromStr for RepoId {
    type Err = RepoIdError;

    /// Reads `owner/name` (a trailing `.git` and `/` are dropped), or a git URL.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let trimmed = s.trim().trim_end_matches('/');
        let trimmed = trimmed.strip_suffix(".git").unwrap_or(trimmed);
        let mut parts = trimmed.split('/');
        match (parts.next(), parts.next(), parts.next()) {
            (Some(owner), Some(name), None)
                if valid(owner) && valid(name) && !trimmed.contains(':') =>
            {
                Ok(Self {
                    owner: owner.to_owned(),
                    name: name.to_owned(),
                })
            }
            _ if trimmed.contains(':') => Self::from_url(trimmed),
            _ => Err(RepoIdError(s.to_owned())),
        }
    }
}

fn valid(part: &str) -> bool {
    !part.is_empty()
        && part
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
}

impl fmt::Display for RepoId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(owner: &str, name: &str) -> RepoId {
        RepoId {
            owner: owner.to_owned(),
            name: name.to_owned(),
        }
    }

    #[test]
    fn reads_owner_slash_name() {
        assert_eq!(
            "FPGSchiba/theos-loom".parse(),
            Ok(id("FPGSchiba", "theos-loom"))
        );
        assert_eq!(id("a", "b").to_string(), "a/b");
    }

    #[test]
    fn reads_git_urls() {
        for url in [
            "https://github.com/FPGSchiba/theos-loom",
            "https://github.com/FPGSchiba/theos-loom.git",
            "https://github.com/FPGSchiba/theos-loom/",
            "git@github.com:FPGSchiba/theos-loom.git",
            "ssh://git@github.com/FPGSchiba/theos-loom.git",
        ] {
            assert_eq!(url.parse(), Ok(id("FPGSchiba", "theos-loom")), "{url}");
        }
    }

    #[test]
    fn refuses_what_is_no_repository() {
        for bad in [
            "",
            "one",
            "a/b/c",
            "/b",
            "a/",
            "https://github.com/a",
            "a b/c",
        ] {
            assert!(bad.parse::<RepoId>().is_err(), "{bad:?}");
        }
    }
}
