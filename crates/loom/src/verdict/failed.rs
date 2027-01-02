//! What a check says when a read of a captured run fails (spec P05 §11.4): the run's data is at
//! fault ([`CheckError::TooLarge`], a finding), or Loom's repository, or the host.
//!
//! The typed error decides. What a git that ran too long was reading is the worker's (ruling R-am); a
//! git that did not start says nothing of it.

use loom_gate::GateError;
use loom_run::check::CheckError;
use loom_run::git::GitError;

use crate::git_auth::AuthError;
use crate::inspect::InspectError;

/// A git that read the run's data failed.
pub(super) fn of_git(error: GitError) -> CheckError {
    match error {
        GitError::TimedOut { .. } => CheckError::TooLarge(error.to_string()),
        GitError::Failed { .. } | GitError::Spawn { .. } | GitError::WorkerClone { .. } => {
            error.into()
        }
    }
}

fn of_auth(error: AuthError) -> CheckError {
    match error {
        AuthError::Git(e) => of_git(e),
        AuthError::MissingToken { .. } => CheckError::NotRun(error.to_string()),
    }
}

/// A read of the inspection repository failed.
pub(super) fn of_inspect(error: InspectError) -> CheckError {
    match error {
        InspectError::Git(e) => of_git(e),
        InspectError::Auth(e) => of_auth(e),
        InspectError::Refused(why) => CheckError::TooLarge(why),
        InspectError::Io { what, path, source } => CheckError::Io {
            what: format!("cannot {what} {}", path.display()),
            source,
        },
        // Only the base's: what of the run's own tree takes too long is found before.
        InspectError::OutOfTime(_) => CheckError::Io {
            what: "the base".to_owned(),
            source: std::io::Error::new(std::io::ErrorKind::TimedOut, error.to_string()),
        },
        InspectError::HostGit { .. } => CheckError::NotRun(error.to_string()),
        InspectError::Bundle(_)
        | InspectError::Rejected(_)
        | InspectError::Config(_)
        | InspectError::Name(_) => CheckError::Git(error.to_string()),
    }
}

/// A read of the run's commits and files for P06's rules failed.
pub(super) fn of_gate(error: GateError) -> CheckError {
    match error {
        GateError::Git(e) => of_git(e),
        GateError::Auth(e) => of_auth(e),
        GateError::TooLarge(why) | GateError::OutOfTime(why) => CheckError::TooLarge(why),
        GateError::FileTooLarge { .. }
        | GateError::PathClash { .. }
        | GateError::BadPath { .. } => CheckError::TooLarge(error.to_string()),
        GateError::Io { path, source } => CheckError::Io {
            what: format!("cannot use {path}"),
            source,
        },
        GateError::Output { .. }
        | GateError::Github(_)
        | GateError::Records(_)
        | GateError::BadRevision(_)
        | GateError::BadRefspec(_)
        | GateError::BadComponent(_) => CheckError::Git(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn slow() -> GitError {
        GitError::TimedOut {
            command: "git ls-tree".into(),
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

    // What a worker can cause by what it leaves is never an error that is asked for again.
    // AC: TU-05.4
    #[test]
    fn what_the_run_s_data_causes_is_the_worker_s() {
        for error in [
            of_git(slow()),
            of_inspect(InspectError::Git(slow())),
            of_inspect(InspectError::Refused("more than 9 entries".into())),
            of_gate(GateError::Git(slow())),
            of_gate(GateError::TooLarge("9 files".into())),
            of_gate(GateError::BadPath { path: "a".into() }),
            of_gate(GateError::PathClash { path: "a".into() }),
            of_gate(GateError::FileTooLarge {
                path: "a".into(),
                size: 2,
                cap: 1,
            }),
        ] {
            assert!(matches!(error, CheckError::TooLarge(_)), "{error:?}");
            assert!(error.is_the_workers(), "{error:?}");
        }
    }

    // AC: TU-05.4
    #[test]
    fn what_the_host_or_the_repository_causes_is_not_the_worker_s() {
        let token = || AuthError::MissingToken { var: "T".into() };
        for error in [
            of_git(no_git()),
            of_inspect(InspectError::Git(no_git())),
            of_inspect(InspectError::Auth(AuthError::Git(no_git()))),
            of_inspect(InspectError::Auth(token())),
            of_inspect(InspectError::HostGit { found: "1".into() }),
            of_gate(GateError::Git(no_git())),
            of_gate(GateError::Auth(token())),
        ] {
            assert!(matches!(error, CheckError::NotRun(_)), "{error:?}");
            assert!(!error.is_the_workers(), "{error:?}");
        }
        let io = InspectError::Io {
            what: "write",
            path: "p".into(),
            source: disk(),
        };
        let gate_io = GateError::Io {
            path: "p".into(),
            source: disk(),
        };
        let slow_base = of_inspect(InspectError::OutOfTime("slow".into()));
        for error in [of_inspect(io), of_gate(gate_io), slow_base] {
            assert!(matches!(error, CheckError::Io { .. }), "{error:?}");
        }
        for error in [
            of_inspect(InspectError::Config("c".into())),
            of_gate(GateError::BadRevision("-x".into())),
        ] {
            assert!(matches!(error, CheckError::Git(_)), "{error:?}");
            assert!(!error.is_the_workers(), "{error:?}");
        }
    }
}
