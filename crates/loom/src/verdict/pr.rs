//! The run's open pull request, as the verdict needs it.
//!
//! [`PrView`] is the seam: inside the container [`GhCli`] asks `gh`; Loom's driver passes an
//! adapter of its GitHub client; tests pass a fake. The facts are P04's [`PrFacts`], which the one
//! `gh pr view` runner ([`loom_run::check::pr_view`]) fills.

use std::path::Path;

use loom_core::decider::BoxFuture;
use loom_run::check::{CheckError, pr_view};

/// What the verdict reads of a pull request: number, state, title, body, head, base.
pub use loom_run::check::PrView as PrFacts;

/// Finds the pull request of the branch checked out in a work tree.
pub trait PrView: Send + Sync {
    /// The pull request of the branch checked out in `work`; `None` when it has none.
    fn pr<'a>(&'a self, work: &'a Path) -> BoxFuture<'a, Result<Option<PrFacts>, CheckError>>;
}

/// The `gh` CLI, run in the work tree. It blocks on the process, so it is for the container side
/// only (the stop hook and `loom kit check`); Loom's driver passes its async GitHub client.
#[derive(Debug, Clone, Copy, Default)]
pub struct GhCli;

impl PrView for GhCli {
    fn pr<'a>(&'a self, work: &'a Path) -> BoxFuture<'a, Result<Option<PrFacts>, CheckError>> {
        Box::pin(async move { pr_view(work) })
    }
}
