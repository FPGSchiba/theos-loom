//! The place of a fault of Loom's when it captures or judges a run, told from the typed error where
//! it happened (spec P05 §11.2), never from its message. A new error variant is one new arm here, and
//! the compiler asks for it.
//!
//! Whether a repository that failed was away or refused what was asked of it is not told here, but asked
//! once for every step (`crate::step::fault`).

use loom_core::fault::{Fault, Place};
use loom_core::state::ItemKind;
use loom_plan::ReadError;
use loom_run::check::CheckError;
use loom_run::git::GitError;
use loom_store::runs::RunRow;

use crate::git_auth::AuthError;
use crate::inspect::InspectError;
use crate::step::StepError;

fn repository(repo: &str) -> Place {
    Place::Repository {
        repo: repo.to_owned(),
    }
}

/// A git that failed on `repo`, its remote or Loom's inspection repository of it, is the
/// repository's; one that does not run is the host's.
fn git(error: &GitError, repo: &str) -> Place {
    match error {
        GitError::Failed { .. } | GitError::TimedOut { .. } => repository(repo),
        GitError::Spawn { .. } | GitError::WorkerClone { .. } => Place::Host,
    }
}

/// The fault of `error`, which Loom's inspection repository of `repo` (`owner/name`) gave.
pub(crate) fn inspect(error: &InspectError, repo: &str) -> Fault {
    let place = match error {
        InspectError::Git(e) | InspectError::Auth(AuthError::Git(e)) => git(e, repo),
        InspectError::Auth(AuthError::MissingToken { .. })
        | InspectError::Io { .. }
        | InspectError::HostGit { .. }
        | InspectError::OutOfTime(_) => Place::Host,
        InspectError::Bundle(_)
        | InspectError::Rejected(_)
        | InspectError::Config(_)
        | InspectError::Refused(_)
        | InspectError::Name(_) => repository(repo),
    };
    Fault::new(place, error.to_string())
}

/// The fault of a read of the remote of `repo` (`Remote`).
pub(super) fn remote(error: &StepError, repo: &str) -> Fault {
    let place = match error {
        StepError::Git(e) => git(e, repo),
        StepError::Inspect(e) => return inspect(e, repo),
        StepError::MissingToken { .. } | StepError::Io { .. } => Place::Host,
        // The remote's own (a URL git would read as an option), or nothing a read of it gives.
        StepError::Plan(_)
        | StepError::Clone(_)
        | StepError::BadUrl(_)
        | StepError::StaleBranch { .. }
        | StepError::Store(_)
        | StepError::Github(_)
        | StepError::Driver(_)
        | StepError::Decider(_)
        | StepError::Poll(_)
        | StepError::ItemGone { .. }
        | StepError::Component { .. }
        | StepError::Run { .. }
        | StepError::NoPullRequest { .. }
        | StepError::NotMerged { .. } => repository(repo),
    };
    Fault::new(place, error.to_string())
}

/// The fault of a verdict on the run `row` that could not be made. What the worker left unreadable is a
/// finding, not an error; where such an error comes here all the same, it is the item's.
pub(super) fn check(error: &CheckError, row: &RunRow) -> Fault {
    Fault::new(
        check_place(error, &row.inputs.repo.slug, row.kind, &row.key),
        format!("the verdict could not be made: {error}"),
    )
}

/// The place of [`check`]'s fault, of a run on the item `key` in the repository `repo`.
fn check_place(error: &CheckError, repo: &str, kind: ItemKind, key: &str) -> Place {
    match error {
        CheckError::Git(_) | CheckError::Gh(_) => repository(repo),
        CheckError::NotRun(_)
        | CheckError::Io { .. }
        | CheckError::DeciderLog(_)
        | CheckError::Plan(ReadError::NotADirectory(_) | ReadError::Io { .. }) => Place::Host,
        CheckError::RoleMismatch { .. }
        | CheckError::MissingField { .. }
        | CheckError::OutsideWork { .. }
        | CheckError::NotLoaded(_)
        | CheckError::DocumentTooBig { .. }
        | CheckError::TooLarge(_)
        | CheckError::Log { .. }
        | CheckError::Plan(ReadError::NoLoomToml(_)) => Place::Item {
            kind,
            key: key.to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn away() -> GitError {
        GitError::TimedOut {
            command: "git fetch".into(),
            limit: Duration::from_secs(1),
        }
    }

    fn no_git() -> GitError {
        GitError::Spawn {
            command: "git".into(),
            source: std::io::Error::other("no git"),
        }
    }

    fn disk() -> std::io::Error {
        std::io::Error::other("disk")
    }

    // AC: TU-05.4
    #[test]
    fn what_fails_on_a_repository_is_its_fault_and_the_machine_s_is_the_host_s() {
        let token = || AuthError::MissingToken { var: "T".into() };
        for (error, place) in [
            (InspectError::Git(away()), repository("o/n")),
            (
                InspectError::Auth(AuthError::Git(away())),
                repository("o/n"),
            ),
            (InspectError::Config("c".into()), repository("o/n")),
            (InspectError::Git(no_git()), Place::Host),
            (InspectError::OutOfTime("slow".into()), Place::Host),
            (InspectError::Auth(token()), Place::Host),
        ] {
            let text = error.to_string();
            assert_eq!(inspect(&error, "o/n"), Fault::new(place.clone(), text));
            let same = remote(&StepError::Inspect(error), "o/n");
            assert_eq!(same.place, place);
        }
        for (error, place) in [
            (StepError::Git(away()), repository("o/n")),
            (StepError::Git(no_git()), Place::Host),
            (StepError::MissingToken { var: "T".into() }, Place::Host),
            (StepError::io("read")(disk()), Place::Host),
            (StepError::BadUrl("-x".into()), repository("o/n")),
        ] {
            assert_eq!(remote(&error, "o/n").place, place, "{error}");
        }
    }

    // AC: TU-05.4
    #[test]
    fn a_verdict_that_cannot_be_made_is_told_at_its_place() {
        let item = Place::Item {
            kind: ItemKind::Story,
            key: "S1".into(),
        };
        let io = CheckError::Io {
            what: "read".into(),
            source: disk(),
        };
        for (error, place) in [
            (CheckError::Gh("502".into()), repository("o/n")),
            (CheckError::Git("no".into()), repository("o/n")),
            (io, Place::Host),
            (CheckError::from(no_git()), Place::Host),
            (CheckError::from(away()), repository("o/n")),
            (
                CheckError::Plan(ReadError::NotADirectory("gone".into())),
                Place::Host,
            ),
            (CheckError::NotLoaded("the tip"), item),
        ] {
            let told = check_place(&error, "o/n", ItemKind::Story, "S1");
            assert_eq!(told, place, "{error}");
        }
    }
}
