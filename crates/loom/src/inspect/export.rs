//! A commit or a tree of an inspection repository written into a folder of Loom's (spec P05 §10.4):
//! the planning tree of a slicer's snapshot, of its base and of a merge that is not made. The
//! verdict and the finish read it from here both, so they agree on what a worker's tree can do wrong.

use loom_gate::GateError;
use loom_gate::repo::{Checkout, ExportCaps};
use tempfile::TempDir;

use super::{InspectError, InspectRepo};

/// The caps of an export of `repo`'s run data (H5): its bundle cap as the bytes, its time, the default
/// file count.
fn caps(repo: &InspectRepo) -> ExportCaps {
    ExportCaps {
        max_bytes: repo.limits().max_bundle_bytes,
        time: repo.limits().export_time,
        ..ExportCaps::default()
    }
}

impl InspectRepo {
    /// Exports the commit or tree `rev` into a scratch folder of its own (P06's `export_tree`, which
    /// refuses escaping paths and is capped).
    ///
    /// The inner `Err` is why its content cannot be written out: over the caps, a path that cannot be a
    /// file here, two paths that are one. The same content fails again, so whoever made it is at fault.
    ///
    /// # Errors
    /// [`InspectError::OutOfTime`] when it took too long: whoever asks knows whether the content was
    /// written out in time before. Any other [`InspectError`] for what says nothing of the content: the
    /// disk, a git that does not run, a repository that lost the commit.
    pub async fn export(&self, rev: &str) -> Result<Result<TempDir, String>, InspectError> {
        let folder = tempfile::tempdir().map_err(InspectError::io(
            "make a scratch folder in",
            &std::env::temp_dir(),
        ))?;
        let written = Checkout::at(self.path())
            .export_tree(rev, folder.path(), caps(self))
            .await;
        match written {
            Ok(()) => Ok(Ok(folder)),
            Err(
                error @ (GateError::TooLarge(_)
                | GateError::PathClash { .. }
                | GateError::BadPath { .. }),
            ) => Ok(Err(error.to_string())),
            Err(error) => Err(of_gate(error)),
        }
    }
}

/// An error of an export that is not its content's.
fn of_gate(error: GateError) -> InspectError {
    match error {
        GateError::OutOfTime(why) => InspectError::OutOfTime(why),
        GateError::Git(e) => InspectError::Git(e),
        GateError::Auth(e) => InspectError::Auth(e),
        GateError::Io { path, source } => InspectError::Io {
            what: "write",
            path: path.into(),
            source,
        },
        // What git said of its own objects did not read, or what no export gives.
        GateError::Output { .. }
        | GateError::Github(_)
        | GateError::Records(_)
        | GateError::BadRevision(_)
        | GateError::BadRefspec(_)
        | GateError::BadComponent(_)
        | GateError::PathClash { .. }
        | GateError::BadPath { .. }
        | GateError::FileTooLarge { .. }
        | GateError::TooLarge(_) => InspectError::Config(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use loom_run::git::GitError;

    use super::*;
    use crate::git_auth::AuthError;

    // AC: TU-05.4
    #[test]
    fn an_export_s_error_keeps_what_it_says_of_the_host_and_the_time() {
        let no_git = || GitError::Spawn {
            command: "git".into(),
            source: std::io::Error::other("no git"),
        };
        let disk = GateError::Io {
            path: "p".into(),
            source: std::io::Error::other("disk"),
        };
        let slow = of_gate(GateError::OutOfTime("slow".into()));
        assert!(matches!(slow, InspectError::OutOfTime(why) if why == "slow"));
        assert!(matches!(
            of_gate(GateError::Git(no_git())),
            InspectError::Git(GitError::Spawn { .. })
        ));
        assert!(matches!(
            of_gate(GateError::Auth(AuthError::Git(no_git()))),
            InspectError::Auth(_)
        ));
        assert!(matches!(of_gate(disk), InspectError::Io { .. }));
        // What git said of its own objects does not read: Loom's repository is broken.
        let broken = of_gate(GateError::BadRevision("-x".into()));
        assert!(matches!(broken, InspectError::Config(_)), "{broken:?}");
    }
}
