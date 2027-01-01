//! The place of a fault, told from the typed error where it happened (spec P05 §11.2), never from
//! its message. One function per kind of error; a new error variant is one new arm here, and the
//! compiler asks for it.

use loom_core::fault::{Fault, Place};

use crate::config::SpecError;
use crate::git::GitError;
use crate::kit::KitError;
use crate::launcher::LaunchError;
use crate::provision::ProvisionError;
use crate::workspace::WorkspaceError;

/// The place of a git error of a command that talks to `repo`: a command that failed or ran out of
/// time is the repository's; a `git` that did not start, or that Loom's own guard refused, is the
/// host's.
fn remote(error: &GitError, repo: &str) -> Place {
    match error {
        GitError::Failed { .. } | GitError::TimedOut { .. } => Place::Repository {
            repo: repo.to_owned(),
        },
        GitError::Spawn { .. } | GitError::WorkerClone { .. } => Place::Host,
    }
}

/// The fault of a clone that could not be made: `repo` is the repository's `owner/name`,
/// `component` the id of the component it belongs to. A run without a component (a slicer's, which
/// clones the planning repository) has a bad URL or default branch told at the repository.
#[must_use]
pub fn workspace(error: &WorkspaceError, repo: &str, component: Option<&str>) -> Fault {
    let place = match error {
        WorkspaceError::Git(git) => remote(git, repo),
        WorkspaceError::MissingToken { .. }
        | WorkspaceError::Io { .. }
        | WorkspaceError::Local(_) => Place::Host,
        WorkspaceError::BadBranch(_)
        | WorkspaceError::BadUrl(_)
        | WorkspaceError::NoDefaultBranch(_) => component.map_or_else(
            || Place::Repository {
                repo: repo.to_owned(),
            },
            |component| Place::Component {
                component: component.to_owned(),
            },
        ),
    };
    Fault::new(place, error.to_string())
}

/// The fault of a kit that could not be prepared; `repo` is the kit's repository.
#[must_use]
pub fn kit(error: &KitError, repo: &str) -> Fault {
    let place = match error {
        KitError::Git(git) => remote(git, repo),
        KitError::MissingToken { .. } | KitError::Io { .. } => Place::Host,
        KitError::BadVersion(_)
        | KitError::NoManifest(_)
        | KitError::BadManifest { .. }
        | KitError::VersionMismatch { .. } => Place::Repository {
            repo: repo.to_owned(),
        },
    };
    Fault::new(place, error.to_string())
}

/// The fault of a kit that could not be copied into a clone (`repo` is the kit's repository): a
/// file it should hold is missing or its manifest is bad, which is the kit's; a disk error is the
/// host's.
#[must_use]
pub fn provision(error: &ProvisionError, repo: &str) -> Fault {
    let place = match error {
        ProvisionError::Missing(_) | ProvisionError::Manifest { .. } => Place::Repository {
            repo: repo.to_owned(),
        },
        ProvisionError::Io { .. } => Place::Host,
    };
    Fault::new(place, error.to_string())
}

/// The fault of a launcher that could not start or drive a session: the host's, unless the
/// launcher already named a place ([`LaunchError::Fault`], which the preparation returns).
#[must_use]
pub fn launch(error: &LaunchError) -> Fault {
    match error {
        LaunchError::Fault(fault) => fault.clone(),
        LaunchError::Spawn { .. }
        | LaunchError::Wait(_)
        | LaunchError::NotRootless
        | LaunchError::Stopped
        | LaunchError::Other(_) => Fault::new(Place::Host, error.to_string()),
        #[cfg(target_os = "linux")]
        LaunchError::Podman(_) => Fault::new(Place::Host, error.to_string()),
    }
}

/// The fault of a run spec that cannot be run: Loom built it wrong, so it is the host's.
#[must_use]
pub fn spec(error: &SpecError) -> Fault {
    match error {
        SpecError::BadEnvName(_) | SpecError::ReservedEnvName(_) | SpecError::BadMount { .. } => {
            Fault::new(Place::Host, error.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use loom_core::fault::Place;

    use super::*;
    use crate::git::GitError;
    use crate::kit::KitError;
    use crate::launcher::LaunchError;
    use crate::provision::ProvisionError;
    use crate::workspace::WorkspaceError;

    fn repository() -> Place {
        Place::Repository {
            repo: "o/n".to_owned(),
        }
    }

    fn component() -> Place {
        Place::Component {
            component: "editor".to_owned(),
        }
    }

    fn failed() -> GitError {
        GitError::Failed {
            command: "git fetch".to_owned(),
            status: std::process::Command::new("git")
                .arg("--version")
                .status()
                .expect("git runs"),
            stderr: "repository not found".to_owned(),
        }
    }

    fn timed_out() -> GitError {
        GitError::TimedOut {
            command: "git clone".to_owned(),
            limit: Duration::from_secs(1),
        }
    }

    fn io() -> std::io::Error {
        std::io::Error::other("disk")
    }

    // AC: TU-05.4
    #[test]
    fn a_clone_or_fetch_that_fails_is_the_repository_s() {
        for git in [failed(), timed_out()] {
            let fault = workspace(&WorkspaceError::Git(git), "o/n", Some("editor"));
            assert_eq!(fault.place, repository());
        }
        let fault = workspace(&WorkspaceError::Git(failed()), "o/n", Some("editor"));
        assert!(fault.what.contains("repository not found"), "{fault}");
    }

    // AC: TU-05.4
    #[test]
    fn a_token_variable_that_is_not_set_and_a_disk_error_are_the_host_s() {
        let missing = WorkspaceError::MissingToken { var: "T".into() };
        let disk = WorkspaceError::Io {
            what: "create",
            path: "p".into(),
            source: io(),
        };
        let local = WorkspaceError::Local(failed());
        let no_git = WorkspaceError::Git(GitError::Spawn {
            command: "git".to_owned(),
            source: io(),
        });
        for error in [missing, disk, local, no_git] {
            assert_eq!(workspace(&error, "o/n", Some("editor")).place, Place::Host);
        }
        let fault = workspace(
            &WorkspaceError::MissingToken { var: "T".into() },
            "o/n",
            Some("c"),
        );
        assert!(fault.what.contains("`T`"), "{fault}");
    }

    // AC: TU-05.4
    #[test]
    fn a_bad_url_a_bad_branch_and_a_missing_default_branch_are_the_component_s() {
        for error in [
            WorkspaceError::BadUrl("-x".into()),
            WorkspaceError::BadBranch("-x".into()),
            WorkspaceError::NoDefaultBranch("main".into()),
        ] {
            assert_eq!(workspace(&error, "o/n", Some("editor")).place, component());
        }
    }

    // AC: TU-05.4
    #[test]
    fn the_kit_s_fetch_is_its_repository_s_and_its_disk_the_host_s() {
        assert_eq!(
            kit(&KitError::Git(timed_out()), "k/kit").place,
            Place::Repository {
                repo: "k/kit".to_owned()
            }
        );
        assert_eq!(
            kit(&KitError::NoManifest("p".into()), "k/kit").place,
            Place::Repository {
                repo: "k/kit".to_owned()
            }
        );
        assert_eq!(
            kit(&KitError::BadVersion("-v".into()), "k/kit").place,
            Place::Repository {
                repo: "k/kit".to_owned()
            }
        );
        assert_eq!(
            kit(&KitError::MissingToken { var: "T".into() }, "k/kit").place,
            Place::Host
        );
        let disk = KitError::Io {
            what: "create",
            path: "p".into(),
            source: io(),
        };
        assert_eq!(kit(&disk, "k/kit").place, Place::Host);
    }

    // AC: TU-05.4
    #[test]
    fn every_error_of_a_launcher_is_the_host_s_and_a_fault_passes_unchanged() {
        for error in [
            LaunchError::NotRootless,
            LaunchError::Stopped,
            LaunchError::Other("no image".to_owned()),
            LaunchError::Wait(io()),
            LaunchError::Spawn {
                program: "podman".to_owned(),
                source: io(),
            },
        ] {
            let fault = launch(&error);
            assert_eq!(fault.place, Place::Host, "{error}");
            assert!(fault.what.contains(&error.to_string()), "{fault}");
        }
        let item = loom_core::fault::Fault::new(Place::Decider, "away");
        assert_eq!(launch(&LaunchError::Fault(item.clone())), item);
    }

    // A slicer clones the planning repository: its bad URL is that repository's, not a component's.
    // AC: TU-05.4
    #[test]
    fn without_a_component_a_bad_url_is_the_repository_s() {
        for error in [
            WorkspaceError::BadUrl("-x".into()),
            WorkspaceError::NoDefaultBranch("main".into()),
        ] {
            assert_eq!(workspace(&error, "o/n", None).place, repository());
        }
    }

    // AC: TU-05.4
    #[test]
    fn a_kit_that_does_not_provision_is_its_repository_s_fault_and_a_disk_error_the_host_s() {
        let kit_repo = Place::Repository {
            repo: "k/kit".to_owned(),
        };
        for error in [
            ProvisionError::Missing("bin".into()),
            ProvisionError::Manifest {
                path: "bmod.toml".into(),
                message: "bad".to_owned(),
            },
        ] {
            assert_eq!(provision(&error, "k/kit").place, kit_repo, "{error}");
        }
        let disk = ProvisionError::Io {
            path: "p".into(),
            source: io(),
        };
        assert_eq!(provision(&disk, "k/kit").place, Place::Host);
    }
}
