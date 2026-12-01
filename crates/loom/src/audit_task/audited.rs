//! The head the last finished audit of a component saw, kept as a ref in Loom's own clone:
//! `refs/loom/audited/<branch>`. Only the audit task writes it, after the drift handling of an
//! audit went through, so a fetch by another command (or by an audit that failed) does not hide
//! a merge from the paused poll.

use loom_gate::repo::Checkout;
use loom_run::git::{self, GitError};

/// Where the audited head of `branch` is kept.
fn audited_ref(branch: &str) -> String {
    format!("refs/loom/audited/{branch}")
}

/// Records `head` as the audited head of `branch`.
///
/// # Errors
/// git fails.
pub(super) async fn record(checkout: &Checkout, branch: &str, head: &str) -> Result<(), GitError> {
    git::run_str(
        Some(checkout.path()),
        &["update-ref", &audited_ref(branch), head],
    )
    .await?;
    Ok(())
}

/// The audited head of `branch`; `None` when no audit finished yet.
///
/// # Errors
/// git fails.
pub(super) async fn read(checkout: &Checkout, branch: &str) -> Result<Option<String>, GitError> {
    let name = audited_ref(branch);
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
