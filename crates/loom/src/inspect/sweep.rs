//! What a restart leaves of the runs' data (spec §10.3, P05 §11.4): no run runs in a server that just
//! started, and every run but those whose item still needs them is over. What those need (their
//! capture folder, their refs) waits for their verdict or their finish and is kept; everything else
//! of a run goes.

use std::collections::HashSet;
use std::hash::BuildHasher;
use std::path::Path;

use loom_core::run::RunId;
use loom_gate::repo::RepoId;
use loom_run::capture::CAPTURES;
use loom_run::git::GitError;
use loom_run::workspace::{WorkspaceError, sweep_folders};

use super::{InspectError, InspectRepo};
use crate::git_locks::remove_stale_locks_in;

/// Removes the capture folders and drops the refs of every run that is not in `keep`, in every
/// inspection repository under `data_dir`. Tries everything; returns the first error.
///
/// # Errors
/// [`InspectError`] for a folder that cannot be removed or read, and for a repository that cannot
/// be opened or cleaned.
pub async fn sweep_runs(
    data_dir: &Path,
    keep: &HashSet<RunId, impl BuildHasher>,
) -> Result<(), InspectError> {
    let keep: HashSet<RunId> = keep.iter().copied().collect();
    let mut first = None;
    let mut note = |result: Result<(), InspectError>| {
        if let Err(error) = result {
            tracing::warn!(%error, "could not sweep a leftover of a run's data");
            first.get_or_insert(error);
        }
    };
    let captures = data_dir.join(CAPTURES);
    note(sweep_folders(&captures, &keep).await.map_err(of_folder));
    for id in repositories(data_dir)? {
        note(clean(data_dir, &id, &keep).await);
    }
    first.map_or(Ok(()), Err)
}

fn of_folder(error: WorkspaceError) -> InspectError {
    match error {
        WorkspaceError::Io { what, path, source } => InspectError::Io { what, path, source },
        other => InspectError::Config(other.to_string()),
    }
}

/// Drops the runs of one repository that are not in `keep`, and the locks a killed git left there.
/// One that is broken (it does not open, it has a half-written ref, it lost an object of a kept run)
/// is deleted: it is a cache. The next run makes it again, and a kept run's commits come back from its
/// capture and from GitHub.
async fn clean(data_dir: &Path, id: &RepoId, keep: &HashSet<RunId>) -> Result<(), InspectError> {
    let path = super::path_of(data_dir, id);
    let cleaned = async {
        remove_stale_locks_in(&path)
            .await
            .map_err(InspectError::io("remove the locks in", &path))?;
        let repo = InspectRepo::open(data_dir, id).await?;
        repo.drop_all_but(keep).await
    };
    match cleaned.await {
        Ok(()) => Ok(()),
        Err(error) if !is_broken(&error) => Err(error),
        Err(error) => {
            tracing::warn!(%error, repo = %path.display(), "the inspection repository is made again");
            loom_run::remove_tree(&path)
                .await
                .map_err(InspectError::io("remove", &path))
        }
    }
}

/// Whether `error` shows that the repository itself is broken. A git that did not run, or not to its
/// end, shows nothing, and the repository may hold what nothing else does: a slicer's commit with the
/// keys (`super::made_ref`), which its finish may have pushed already.
fn is_broken(error: &InspectError) -> bool {
    match error {
        InspectError::Git(GitError::Failed { .. })
        | InspectError::Config(_)
        | InspectError::Io { .. } => true,
        InspectError::Git(
            GitError::Spawn { .. } | GitError::TimedOut { .. } | GitError::WorkerClone { .. },
        )
        | InspectError::HostGit { .. }
        | InspectError::Name(_)
        | InspectError::Auth(_)
        | InspectError::Bundle(_)
        | InspectError::Rejected(_)
        | InspectError::Refused(_)
        | InspectError::OutOfTime(_) => false,
    }
}

/// The repositories under `<data_dir>/inspect/<owner>/<name>.git`.
fn repositories(data_dir: &Path) -> Result<Vec<RepoId>, InspectError> {
    let root = data_dir.join("inspect");
    let mut found = Vec::new();
    for owner in dirs(&root)? {
        // The scratch folders live beside the owners; they hold no repository.
        if owner == "tmp" {
            continue;
        }
        for name in dirs(&root.join(&owner))? {
            if let Some(name) = name.strip_suffix(".git") {
                found.push(RepoId {
                    owner: owner.clone(),
                    name: name.to_owned(),
                });
            }
        }
    }
    Ok(found)
}

/// The names of the folders in `dir`; none when `dir` does not exist.
fn dirs(dir: &Path) -> Result<Vec<String>, InspectError> {
    let listing = match std::fs::read_dir(dir) {
        Ok(listing) => listing,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(InspectError::io("read", dir)(e)),
    };
    let mut names = Vec::new();
    for entry in listing {
        let entry = entry.map_err(InspectError::io("read", dir))?;
        if entry.file_type().is_ok_and(|t| t.is_dir())
            && let Some(name) = entry.file_name().to_str()
        {
            names.push(name.to_owned());
        }
    }
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-05.4, TU-05.6
    #[test]
    fn a_git_that_did_not_run_to_its_end_says_nothing_of_the_repository() {
        let spawn = GitError::Spawn {
            command: "git".into(),
            source: std::io::Error::other("no git"),
        };
        let slow = GitError::TimedOut {
            command: "git".into(),
            limit: std::time::Duration::from_secs(1),
        };
        for error in [
            InspectError::Git(spawn),
            InspectError::Git(slow),
            InspectError::HostGit { found: "1".into() },
            InspectError::Name("n".into()),
        ] {
            assert!(!is_broken(&error), "{error}");
        }
        let lock =
            InspectError::io("remove the locks in", Path::new("p"))(std::io::Error::other("d"));
        for error in [InspectError::Config("c".into()), lock] {
            assert!(is_broken(&error), "{error}");
        }
    }
}
