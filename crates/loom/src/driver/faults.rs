//! The place of a fault of Loom's when it captures or judges a run, told from the typed error where
//! it happened (spec P05 §11.2), never from its message. A new error variant is one new arm here, and
//! the compiler asks for it.

use loom_core::fault::{Fault, Place};
use loom_plan::ReadError;
use loom_run::check::CheckError;
use loom_run::git::GitError;

use super::RunPlan;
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
pub(super) fn inspect(error: &InspectError, repo: &str) -> Fault {
    let place = match error {
        InspectError::Git(e) | InspectError::Auth(AuthError::Git(e)) => git(e, repo),
        InspectError::Auth(AuthError::MissingToken { .. })
        | InspectError::Io { .. }
        | InspectError::HostGit { .. } => Place::Host,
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

/// The fault of a verdict on a run of `plan` that could not be made. What the worker left unreadable is
/// a finding, not an error; where such an error comes here all the same, it is the item's.
pub(super) fn check(error: &CheckError, plan: &RunPlan) -> Fault {
    let place = match error {
        CheckError::Git(_) | CheckError::Gh(_) => repository(&plan.repo_slug),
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
            kind: plan.item.kind,
            key: plan.item.key.clone(),
        },
    };
    Fault::new(place, format!("the verdict could not be made: {error}"))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use loom_core::kit::Role;
    use loom_core::state::{ItemKind, ItemRef};
    use loom_run::caps::Caps;
    use loom_run::config::KitRef;

    use super::*;
    use crate::poll::PlanningClone;

    fn plan() -> RunPlan {
        RunPlan {
            item: ItemRef {
                project: "p".into(),
                kind: ItemKind::Story,
                key: "S1".into(),
                component: "c".into(),
                epic: None,
            },
            role: Role::Implementer,
            attempt: 1,
            earlier_runs: Vec::new(),
            planning: PlanningClone::at("/nowhere"),
            repo_url: "u".into(),
            repo_slug: "o/n".into(),
            branch: "story/S1".into(),
            default_branch: "main".into(),
            kit: KitRef {
                repository: "k".into(),
                version: "v1".into(),
            },
            kit_slug: "o/kit".into(),
            caps: Caps::default(),
            model: None,
        }
    }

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
            (StepError::Plan("-x".into()), repository("o/n")),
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
            let fault = check(&error, &plan());
            assert_eq!(fault.place, place, "{error}");
            assert!(fault.what.contains(&error.to_string()), "{fault}");
        }
    }
}
