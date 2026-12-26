//! What replacing a branch would drop (spec P05 R-f): the commits that only its old tip holds, and
//! the run each says it was made by.
//!
//! The answer comes from Loom's own repository, after the tip was fetched into it, under the caps of
//! every git there. The `Loom-Run` trailer that the clone's `commit-msg` hook writes is the
//! worker's claim. That is enough here: it keeps Loom from overwriting a person's work by accident,
//! it proves nothing about a hostile worker.

use loom_run::capture::manifest::is_sha;

use super::content::MAX_RANGE_COMMITS;
use super::{InspectError, InspectRepo};

/// A commit that would be on no kept branch any more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dropped {
    /// The commit.
    pub sha: String,
    /// The values of its `Loom-Run` trailers; none for a commit that no run's hook saw.
    pub runs: Vec<String>,
}

impl InspectRepo {
    /// The commits reachable from `tip` and from none of `kept`, newest first; all of them are shas
    /// of commits in this repository.
    ///
    /// # Errors
    /// [`InspectError::Name`] for something that is no sha; [`InspectError::Refused`] for more than
    /// [`MAX_RANGE_COMMITS`] commits; [`InspectError::Git`] when a commit is not here or git fails.
    pub async fn dropped(&self, tip: &str, kept: &[&str]) -> Result<Vec<Dropped>, InspectError> {
        if let Some(bad) = std::iter::once(&tip).chain(kept).find(|sha| !is_sha(sha)) {
            return Err(InspectError::Name(format!("commit {bad:?}")));
        }
        let mut args = vec![
            "log",
            "--format=%H %(trailers:key=Loom-Run,valueonly,unfold,separator=%x20)",
            tip,
            "--not",
        ];
        args.extend(kept);
        args.push("--");
        let listing = self
            .listing_at_most(&args, b'\n', MAX_RANGE_COMMITS, "the branch's own commits")
            .await?;
        Ok(String::from_utf8_lossy(&listing)
            .lines()
            .filter_map(|line| {
                let mut words = line.split_whitespace().map(str::to_owned);
                Some(Dropped {
                    sha: words.next()?,
                    runs: words.collect(),
                })
            })
            .collect())
    }
}
