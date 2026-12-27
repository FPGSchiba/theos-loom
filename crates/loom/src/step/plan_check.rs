//! `loom plan check` on a state of the planning repo that only Loom's inspection repository holds:
//! a slicing as its worker left it, or as its merge would make it.
//!
//! A slicing is judged by the errors it brings ([`loom_plan::new_errors`]): one the planning repo
//! had before is not the slicer's to fix, and must not hold its work back.

use std::path::Path;

use loom_gate::GateError;
use loom_gate::repo::Checkout;
use tempfile::TempDir;

use super::StepError;
use crate::inspect::InspectRepo;
use crate::verdict::export_caps;

/// Exports the commit or tree `rev` of `repo` into a scratch folder of Loom's (P06's `export_tree`,
/// which refuses escaping paths and is capped, H5). The inner `Err` is why its content cannot be
/// written out (over the caps, two paths that are one file here): the same content fails again.
pub(super) async fn export(
    repo: &InspectRepo,
    rev: &str,
) -> Result<Result<TempDir, String>, StepError> {
    let folder = tempfile::tempdir().map_err(StepError::io("cannot make a scratch folder"))?;
    match Checkout::at(repo.path())
        .export_tree(rev, folder.path(), export_caps(repo))
        .await
    {
        Ok(()) => Ok(Ok(folder)),
        Err(e @ (GateError::TooLarge(_) | GateError::PathClash { .. })) => Ok(Err(e.to_string())),
        Err(e) => Err(StepError::Plan(format!("cannot export {rev}: {e}"))),
    }
}

/// Judges the planning tree in `now` against the one in `base`. The inner `Err` is the first error
/// that is new, or why `now` does not read at all.
pub(super) async fn judge(base: &Path, now: &Path) -> Result<Result<(), String>, StepError> {
    let (base, now) = (base.to_path_buf(), now.to_path_buf());
    tokio::task::spawn_blocking(move || compare(&base, &now))
        .await
        .map_err(|e| StepError::Plan(e.to_string()))
}

fn compare(base: &Path, now: &Path) -> Result<(), String> {
    let now = loom_plan::read(now).map_err(|e| e.to_string())?;
    let base = loom_plan::read(base).map_err(|e| e.to_string())?;
    match loom_plan::new_errors(&base, &now).first() {
        None => Ok(()),
        Some(f) => Err(format!("{}: {}", f.path, f.message)),
    }
}
