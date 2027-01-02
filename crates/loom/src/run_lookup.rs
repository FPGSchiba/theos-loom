//! P06's [`RunLookup`] on Loom's run records (decision 0042).

use loom_gate::ports::{BoxFuture, PortError, RunLookup, RunRecord};
use loom_gate::repo::RepoId;
use loom_store::runs::RunStore;

/// Finds the story behind a pull request and every run of that story since its last restart.
#[derive(Debug, Clone)]
pub struct StoreRunLookup {
    store: RunStore,
}

impl StoreRunLookup {
    /// A lookup on `store`.
    #[must_use]
    pub fn new(store: RunStore) -> Self {
        Self { store }
    }
}

fn unavailable(e: impl std::fmt::Display) -> PortError {
    PortError::Unavailable(e.to_string())
}

impl RunLookup for StoreRunLookup {
    fn run_for_pr<'a>(
        &'a self,
        repo: &'a RepoId,
        pr: u64,
    ) -> BoxFuture<'a, Result<Option<RunRecord>, PortError>> {
        Box::pin(async move {
            let Some(row) = self
                .store
                .pr_for(&repo.to_string(), pr)
                .await
                .map_err(unavailable)?
            else {
                return Ok(None);
            };
            let runs = self
                .store
                .runs_of(&row.project, &row.story)
                .await
                .map_err(unavailable)?;
            Ok(Some(RunRecord {
                story: row.story,
                runs: runs.into_iter().map(|r| r.id).collect(),
            }))
        })
    }
}
