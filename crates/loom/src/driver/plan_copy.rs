//! The planning copy of a run (spec R-i): the files its role may read, copied from Loom's own
//! planning clone into `<data_dir>/runs/<id>/plan`. The selection is `loom_plan::copy`'s; this
//! module copies, hashes what it copied and discards a partial copy.

use std::path::Path;

use loom_core::kit::Role;
use loom_plan::PlanningRepo;
use loom_plan::copy::{CopyError, copy_into, files_for};

use crate::poll::hash::content_hash;

/// Why the planning copy could not be made.
#[derive(Debug, thiserror::Error)]
pub(super) enum PlanCopyError {
    /// The files could not be chosen or copied.
    #[error(transparent)]
    Copy(#[from] CopyError),
    /// The copy could not be read back to hash it.
    #[error("cannot hash the planning copy: {0}")]
    Hash(#[from] std::io::Error),
}

/// A planning copy as it was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PlanCopy {
    /// The sha256 of the whole copy.
    pub hash: String,
    /// Each file of the copy, by its path under the copy, with the sha256 of that file.
    pub files: Vec<(String, String)>,
}

/// Copies what `role` may read for the story `key` from `repo` into `dest` and returns what it
/// copied. A copy that failed half-way is removed (B6: `copy_into` may leave one).
pub(super) fn build(
    repo: &PlanningRepo,
    role: Role,
    key: &str,
    dest: &Path,
) -> Result<PlanCopy, PlanCopyError> {
    let result = files_for(repo, role, key)
        .map_err(PlanCopyError::from)
        .and_then(|files| {
            copy_into(&repo.root, &files, dest)?;
            let mut names: Vec<String> = files
                .iter()
                .map(|f| f.to_string_lossy().replace('\\', "/"))
                .collect();
            names.sort();
            names.dedup();
            let files = names
                .iter()
                .map(|name| {
                    Ok((
                        name.clone(),
                        content_hash(dest, std::slice::from_ref(name))?,
                    ))
                })
                .collect::<Result<Vec<_>, std::io::Error>>()?;
            Ok(PlanCopy {
                hash: content_hash(dest, &names)?,
                files,
            })
        });
    if result.is_err() {
        discard(dest);
    }
    result
}

/// Removes the planning copy; one that is not there is fine.
pub(super) fn discard(dest: &Path) {
    if let Err(e) = std::fs::remove_dir_all(dest)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(copy = %dest.display(), "cannot remove the planning copy: {e}");
    }
}
