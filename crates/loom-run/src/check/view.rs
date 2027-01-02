//! What a role check reads of a run: [`RepoView`] (decision 0058, spec §10.6).
//!
//! The checks are written once, against this trait. Inside the container the view is
//! [`CloneView`](super::CloneView): git and files on `/work`, the worker's own business. On the
//! host it is `loom::verdict::CapturedView`: Loom's inspection repository, the run's refs and the
//! capture's logs, so Loom never runs git in, or reads a file from, a worker's clone.
//!
//! The trait is synchronous (T5). A fact that is asked of GitHub (the pull request, the branch's
//! tip) is looked up before the check by whoever builds the view; the view only hands it over.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::de::DeserializeOwned;

use super::{CheckError, PrView};
use crate::jsonl;

/// The cap on a document the check reads, until the server's `[capture] max_document_bytes` is
/// given: 1 MiB.
pub const DEFAULT_MAX_DOCUMENT_BYTES: u64 = 1024 * 1024;

/// Which state of the run a file is read at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rev {
    /// The commit the run's branch ends at.
    Head,
    /// The run's work tree at its end: what the worker left, committed or not.
    Snapshot,
}

/// A folder holding the planning tree the slicer check reads, kept for as long as this lives.
#[derive(Debug, Clone)]
pub struct PlanTree {
    dir: PathBuf,
    // Dropping the last clone removes a temporary export.
    _keep: Option<Arc<dyn std::any::Any + Send + Sync>>,
}

impl PlanTree {
    /// A folder that stays where it is (a clone's own work tree).
    #[must_use]
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            _keep: None,
        }
    }

    /// A folder that is removed when the last copy of the returned value is dropped.
    #[must_use]
    pub fn owning(dir: impl Into<PathBuf>, keep: Arc<dyn std::any::Any + Send + Sync>) -> Self {
        Self {
            dir: dir.into(),
            _keep: Some(keep),
        }
    }

    /// The folder.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.dir
    }
}

/// The facts of one run that the role checks read. A view is `Send` and `Sync` so the async
/// verdict can hold one across its awaits.
pub trait RepoView: Send + Sync {
    /// The commit the run's branch ends at.
    ///
    /// # Errors
    /// [`CheckError`] when it cannot be read.
    fn head(&self) -> Result<String, CheckError>;

    /// The paths whose content differs between head and the snapshot of the work tree: what the
    /// worker changed and did not commit (untracked files included).
    ///
    /// # Errors
    /// [`CheckError`] when it cannot be read.
    fn dirty_paths(&self) -> Result<Vec<String>, CheckError>;

    /// True when head and the snapshot have equal trees: nothing is left uncommitted.
    ///
    /// # Errors
    /// As [`RepoView::dirty_paths`].
    fn is_clean(&self) -> Result<bool, CheckError> {
        Ok(self.dirty_paths()?.is_empty())
    }

    /// The bytes of the file `path` (repo-relative, `/` separators) at `rev`; `None` when there is
    /// no such file. Capped at the view's document limit.
    ///
    /// # Errors
    /// [`CheckError::DocumentTooBig`] when the file is over the cap; [`CheckError`] when it
    /// cannot be read.
    fn blob_at(&self, rev: Rev, path: &str) -> Result<Option<Vec<u8>>, CheckError>;

    /// The commit the run started from, which [`RepoView::added_paths`] is taken against; `None`
    /// when the view cannot tell (a clone without `origin/HEAD`).
    ///
    /// # Errors
    /// [`CheckError`] when it cannot be read.
    fn base(&self) -> Result<Option<String>, CheckError>;

    /// The files added since `base`, committed or not: in the diff of `base` and the snapshot.
    ///
    /// # Errors
    /// [`CheckError`] when it cannot be read.
    fn added_paths(&self, base: &str) -> Result<BTreeSet<String>, CheckError>;

    /// The bytes of the kit's log `name` (`dispatches.jsonl`, `skills.jsonl`,
    /// `ask-decider.jsonl`); a missing log is empty.
    ///
    /// # Errors
    /// [`CheckError::Log`] when the log is not a plain file within its cap.
    fn log_bytes(&self, name: &str) -> Result<Vec<u8>, CheckError>;

    /// The run's pull request; `None` when it has none.
    ///
    /// # Errors
    /// [`CheckError`] when it cannot be asked.
    fn pr(&self) -> Result<Option<PrView>, CheckError>;

    /// The commit the run's branch has on the remote (GitHub): `None` when the remote has no such
    /// branch. A view of the clone reads its tracking ref; Loom asks GitHub itself.
    ///
    /// # Errors
    /// [`CheckError`] when it cannot be asked.
    fn remote_tip(&self) -> Result<Option<String>, CheckError>;

    /// The planning tree to read for the slicer check. The inner `Err` is a finding: why the
    /// tree is not usable.
    ///
    /// # Errors
    /// [`CheckError`] when it cannot be made.
    fn plan_tree(&self) -> Result<Result<PlanTree, String>, CheckError>;

    /// The planning tree as it was at `base` ([`RepoView::base`]), in a folder of its own.
    ///
    /// # Errors
    /// [`CheckError`] when it cannot be made.
    fn base_tree(&self, base: &str) -> Result<PlanTree, CheckError>;
}

impl dyn RepoView + '_ {
    /// The lines of the log `name`, each a `T`; a missing log is empty.
    ///
    /// # Errors
    /// [`CheckError::Log`] when the log cannot be read or a line is not a `T`.
    pub fn log<T: DeserializeOwned>(&self, name: &str) -> Result<Vec<T>, CheckError> {
        let bytes = self.log_bytes(name)?;
        jsonl::parse(&bytes).map_err(|e| CheckError::Log {
            name: name.to_owned(),
            reason: e.to_string(),
        })
    }
}
