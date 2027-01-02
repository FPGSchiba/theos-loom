//! The place of a fault of Loom's when it captures or judges a run, told from the typed error where
//! it happened (spec P05 §11.2). A new error variant is one new arm here.

use loom_core::fault::{Fault, Place};
use loom_run::git::GitError;

use crate::git_auth::AuthError;
use crate::inspect::InspectError;

/// The fault of `error`, which Loom's inspection repository of `repo` (`owner/name`) gave: a git that
/// failed on it, or a repository that is not as Loom made it, is the repository's; the disk, a token
/// that is not set and a git that does not run are the host's.
pub(super) fn inspect(error: &InspectError, repo: &str) -> Fault {
    let repository = || Place::Repository {
        repo: repo.to_owned(),
    };
    let place = match error {
        InspectError::Git(git) | InspectError::Auth(AuthError::Git(git)) => match git {
            GitError::Failed { .. } | GitError::TimedOut { .. } => repository(),
            GitError::Spawn { .. } | GitError::WorkerClone { .. } => Place::Host,
        },
        InspectError::Auth(AuthError::MissingToken { .. })
        | InspectError::Io { .. }
        | InspectError::HostGit { .. } => Place::Host,
        InspectError::Bundle(_)
        | InspectError::Config(_)
        | InspectError::Refused(_)
        | InspectError::Name(_) => repository(),
    };
    Fault::new(place, error.to_string())
}
