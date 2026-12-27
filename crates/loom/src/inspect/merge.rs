//! What merging a commit into a branch would make (spec P05 R-o): the tree of the merge, without
//! making it. Git's own `merge-tree --write-tree` does the merge in the object store; no ref, no
//! index and no work tree is touched.

use loom_run::capture::manifest::is_sha;
use loom_run::git::GitError;

use super::{InspectError, InspectRepo};

impl InspectRepo {
    /// The tree that a merge of the commit `head` into the commit `into` gives, both of this
    /// repository; `None` when they conflict.
    ///
    /// # Errors
    /// [`InspectError::Name`] for something that is no sha; [`InspectError::Git`] when a commit is
    /// not here, they have no common history, or git fails.
    pub async fn merged_tree(
        &self,
        into: &str,
        head: &str,
    ) -> Result<Option<String>, InspectError> {
        if let Some(bad) = [into, head].into_iter().find(|sha| !is_sha(sha)) {
            return Err(InspectError::Name(format!("commit {bad:?}")));
        }
        // It writes objects: nothing may collect them meanwhile.
        let _guard = self.lock().await;
        match self
            .git(&["merge-tree", "--write-tree", "--no-messages", into, head])
            .await
        {
            Ok(tree) => Ok(Some(tree)),
            // A conflict is told on stdout; git exits the same way when a commit is not here, and
            // says so on stderr.
            Err(GitError::Failed { status, stderr, .. })
                if status.code() == Some(1) && stderr.is_empty() =>
            {
                Ok(None)
            }
            Err(other) => Err(other.into()),
        }
    }
}
