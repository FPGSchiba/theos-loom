//! The run's open pull request, as the verdict needs it.
//!
//! Inside the container [`GhCli`] asks `gh` in the worker's own clone, behind [`PrView`]. Loom's
//! driver asks its GitHub client by repository and branch ([`BranchPrs`]) and never touches the
//! clone (decision 0058). Tests pass fakes. The facts are P04's [`PrFacts`].

use std::path::Path;

use loom_core::decider::BoxFuture;
use loom_run::check::{CheckError, pr_view};

/// What the verdict reads of a pull request: number, state, title, body, head, base.
pub use loom_run::check::PrView as PrFacts;

/// Finds the pull request of the branch checked out in a work tree.
pub trait PrView: Send + Sync {
    /// The run's pull request; `None` when it has none.
    fn pr<'a>(&'a self, work: &'a Path) -> BoxFuture<'a, Result<Option<PrFacts>, CheckError>>;
}

/// Finds the pull request of a branch of a repository by name: Loom's side, which never runs `gh`
/// in a worker's clone.
pub trait BranchPrs: Send + Sync {
    /// The pull request whose head is `branch` of `repo` (`owner/name`); `None` when it has none.
    fn of_branch<'a>(
        &'a self,
        repo: &'a str,
        branch: &'a str,
    ) -> BoxFuture<'a, Result<Option<PrFacts>, CheckError>>;
}

/// The `gh` CLI, run in the work tree. It blocks on the process, so it is for the container side
/// only (the stop hook and `loom kit check`).
#[derive(Debug, Clone, Copy, Default)]
pub struct GhCli;

impl PrView for GhCli {
    fn pr<'a>(&'a self, work: &'a Path) -> BoxFuture<'a, Result<Option<PrFacts>, CheckError>> {
        Box::pin(async move { pr_view(work) })
    }
}
