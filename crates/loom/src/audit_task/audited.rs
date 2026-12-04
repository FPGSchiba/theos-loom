//! The heads the audit task has seen, kept as refs in Loom's own clone:
//! `refs/loom/audited/<branch>`, the head the last finished audit saw, and
//! `refs/loom/unjudged/<branch>`, the last head an audit could not judge every rule of.
//!
//! Only the audit task writes them, after the drift handling of an audit went through, so a
//! fetch by another command (or by an audit that failed) does not hide a merge from the paused
//! poll.

use loom_gate::repo::Checkout;
use loom_run::git::{self, GitError};

/// Which head a ref keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mark {
    /// The head the last finished audit saw.
    Audited,
    /// The last head an audit could not judge every rule of; the paused poll leaves it to the
    /// nightly audit.
    Unjudged,
}

impl Mark {
    /// Where the head of `branch` is kept.
    fn of(self, branch: &str) -> String {
        let folder = match self {
            Self::Audited => "audited",
            Self::Unjudged => "unjudged",
        };
        format!("refs/loom/{folder}/{branch}")
    }
}

/// Records `head` as the `mark` head of `branch`.
///
/// # Errors
/// git fails.
pub(super) async fn record(
    checkout: &Checkout,
    mark: Mark,
    branch: &str,
    head: &str,
) -> Result<(), GitError> {
    git::run_str(
        Some(checkout.path()),
        &["update-ref", &mark.of(branch), head],
    )
    .await?;
    Ok(())
}

/// The `mark` head of `branch`; `None` when none is recorded.
///
/// # Errors
/// git fails.
pub(super) async fn read(
    checkout: &Checkout,
    mark: Mark,
    branch: &str,
) -> Result<Option<String>, GitError> {
    let name = mark.of(branch);
    let listed = git::run_str(
        Some(checkout.path()),
        &["for-each-ref", "--format=%(refname) %(objectname)", &name],
    )
    .await?;
    Ok(listed.lines().find_map(|line| {
        line.split_once(' ')
            .filter(|(refname, _)| *refname == name)
            .map(|(_, sha)| sha.to_owned())
    }))
}
