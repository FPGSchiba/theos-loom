//! What a restart leaves of the runs' data (spec §10.3): no run runs in a server that just
//! started, so every capture folder and every `refs/runs/*` ref belongs to a run whose finish was
//! interrupted. The finish step reads a missing capture as an interrupted run (as it reads a lost
//! clone), so they are all removed, and a run id is never fetched into a repository that still
//! holds refs of it.

use std::path::Path;

use loom_gate::repo::RepoId;

use super::{InspectError, InspectRepo};

/// The folder of the capture folders, under the data directory.
const CAPTURES: &str = "captures";

/// Removes the capture folders and drops the refs of every run in every inspection repository
/// under `data_dir`. Tries everything; returns the first error.
///
/// # Errors
/// [`InspectError`] for a folder that cannot be removed or read, and for a repository that cannot
/// be opened or cleaned.
pub async fn sweep_runs(data_dir: &Path) -> Result<(), InspectError> {
    let mut first = None;
    let mut note = |result: Result<(), InspectError>| {
        if let Err(error) = result {
            tracing::warn!(%error, "could not sweep a leftover of a run's data");
            first.get_or_insert(error);
        }
    };
    let captures = data_dir.join(CAPTURES);
    // A worker could write there, also directories that Loom cannot enter as they are.
    match loom_run::remove_tree(&captures).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => note(Err(InspectError::io("remove", &captures)(e))),
    }
    for id in repositories(data_dir)? {
        note(clean(data_dir, &id).await);
    }
    first.map_or(Ok(()), Err)
}

/// Drops the runs of one repository. One that does not open or cannot be cleaned (a git that was
/// killed left its lock, a disk that was full a half-written ref) is deleted: it is a cache of the
/// mirror and of runs that are over, and the next run makes it again.
async fn clean(data_dir: &Path, id: &RepoId) -> Result<(), InspectError> {
    let cleaned = match InspectRepo::open(data_dir, id).await {
        Ok(repo) => repo.drop_all_runs().await,
        Err(error) => Err(error),
    };
    match cleaned {
        Ok(()) => Ok(()),
        // The host's git is at fault, not the repository.
        Err(error @ (InspectError::HostGit { .. } | InspectError::Name(_))) => Err(error),
        Err(error) => {
            let path = super::path_of(data_dir, id);
            tracing::warn!(%error, repo = %path.display(), "the inspection repository is made again");
            loom_run::remove_tree(&path)
                .await
                .map_err(InspectError::io("remove", &path))
        }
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
