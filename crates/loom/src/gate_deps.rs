//! What `loom audit` and `loom contract` talk to: GitHub, Loom's records and the clones. The
//! commands take a [`Deps`], so tests inject fakes where production builds the real ones.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use loom_core::state::{ItemKind, ItemSnapshot, ItemStatus, StoryStatus};
use loom_gate::audit::SecretScan;
use loom_gate::github::AppClient;
use loom_gate::ports::{
    ApprovalLookup, BoxFuture, CheckPoster, GithubReader, PortError, RunLookup, RunRecord,
};
use loom_gate::repo::RepoId;
use loom_run::git_auth::GitAuth;
use loom_store::runs::RunStore;
use loom_store::state::StateStore;

use crate::gate_config::GateConfig;
use crate::run_lookup::StoreRunLookup;

/// The environment variable of the PostgreSQL database that holds Loom's state. `loom audit
/// --plan` reads R4's merged stories from it, and fails without it rather than skip them.
pub const DATABASE_URL_VAR: &str = "LOOM_DATABASE_URL";

/// Everything the two commands reach outside the process.
pub struct Deps {
    /// Reads repository and pull request facts.
    pub github: Arc<dyn GithubReader>,
    /// Posts check runs.
    pub poster: Arc<dyn CheckPoster>,
    /// The run behind a pull request.
    pub runs: Arc<dyn RunLookup>,
    /// Approvals by Jann.
    pub approvals: Arc<dyn ApprovalLookup>,
    /// The merged stories of a component, for R4.
    pub merged: Arc<dyn MergedStories>,
    /// The Loom GitHub App's id (R3 and R11 pin their checks to it).
    pub app_id: u64,
    /// How R10 runs gitleaks.
    pub secret_scan: SecretScan,
    /// How git signs in to the repositories it clones and fetches.
    pub git_auth: GitAuth,
    /// Where the clones live.
    pub data_dir: PathBuf,
    /// Clone from this URL instead of the repository's GitHub URL; tests point it at a local
    /// repository.
    pub clone_url: Option<String>,
}

impl Deps {
    /// The production dependencies: the App client from `config`, the machine's own credentials
    /// for git (`loom serve` sets the components' token, [`Deps::git_auth`]), no approvals until P07
    /// (said once in the log), and the state store and run records when
    /// [`DATABASE_URL_VAR`] is set; without it, R4's merged stories and the run lookup fail with
    /// an error that names the variable, never pass.
    ///
    /// # Errors
    /// The App's key file can't be used, or the database can't be reached.
    pub async fn production(
        config: &GateConfig,
        lookup: &dyn Fn(&str) -> Option<String>,
    ) -> anyhow::Result<Self> {
        let client = Arc::new(AppClient::new(&config.app)?);
        tracing::info!("no approvals yet (P07): every PR counts as unapproved");
        let (merged, runs): (Arc<dyn MergedStories>, Arc<dyn RunLookup>) =
            if let Some(url) = lookup(DATABASE_URL_VAR).filter(|u| !u.is_empty()) {
                let pool = connect(&url).await?;
                (
                    Arc::new(PgMergedStories::new(StateStore::new(pool.clone()))),
                    Arc::new(StoreRunLookup::new(RunStore::new(pool))),
                )
            } else {
                (Arc::new(NoStore), Arc::new(NoRunRecords))
            };
        Ok(Self {
            app_id: client.app_id(),
            github: client.clone(),
            poster: client,
            runs,
            approvals: Arc::new(NoApprovals),
            merged,
            secret_scan: SecretScan::from_path(),
            git_auth: GitAuth::ambient(),
            data_dir: config.data_dir.clone(),
            clone_url: None,
        })
    }
}

/// The merged stories of a component, as Loom's state has them.
pub trait MergedStories: Send + Sync {
    /// The keys of the stories of `component` in `project` whose state is `merged`.
    fn merged<'a>(
        &'a self,
        project: &'a str,
        component: &'a str,
    ) -> BoxFuture<'a, Result<BTreeSet<String>, PortError>>;
}

/// No state store is configured: asking for the merged stories is an error, so R4 never passes
/// with its merged stories unchecked.
#[derive(Debug, Clone, Copy)]
pub struct NoStore;

impl MergedStories for NoStore {
    fn merged<'a>(
        &'a self,
        _project: &'a str,
        _component: &'a str,
    ) -> BoxFuture<'a, Result<BTreeSet<String>, PortError>> {
        Box::pin(async {
            Err(PortError::Unavailable(format!(
                "{DATABASE_URL_VAR} is required to check R4's merged stories"
            )))
        })
    }
}

/// The merged stories in PostgreSQL, through P02's [`StateStore`].
pub struct PgMergedStories {
    store: StateStore,
}

impl PgMergedStories {
    /// The merged stories of `store`.
    #[must_use]
    pub fn new(store: StateStore) -> Self {
        Self { store }
    }

    /// Connects to the database at `url`.
    ///
    /// # Errors
    /// The connection fails (the message does not repeat the URL, which may hold a password).
    pub async fn connect(url: &str) -> anyhow::Result<Self> {
        Ok(Self::new(StateStore::new(connect(url).await?)))
    }
}

impl MergedStories for PgMergedStories {
    fn merged<'a>(
        &'a self,
        project: &'a str,
        component: &'a str,
    ) -> BoxFuture<'a, Result<BTreeSet<String>, PortError>> {
        Box::pin(async move {
            let items = self
                .store
                .snapshot(project)
                .await
                .map_err(|e| PortError::Unavailable(e.to_string()))?;
            Ok(merged_keys(&items, component))
        })
    }
}

/// The keys of the merged stories of `component` among `items`.
#[must_use]
pub fn merged_keys(items: &[ItemSnapshot], component: &str) -> BTreeSet<String> {
    items
        .iter()
        .filter(|i| i.item.kind == ItemKind::Story && i.item.component == component)
        .filter(|i| i.status == ItemStatus::Story(StoryStatus::Merged))
        .map(|i| i.item.key.clone())
        .collect()
}

/// Connects to the database at `url`, without repeating the URL (it may hold a password).
async fn connect(url: &str) -> anyhow::Result<sqlx::PgPool> {
    sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect(url)
        .await
        .map_err(|_| anyhow::anyhow!("cannot connect to the database of {DATABASE_URL_VAR}"))
}

/// No database is configured: asking for the run behind a pull request is an error, so the
/// contract never judges a PR as the owner's own for want of records.
#[derive(Debug, Clone, Copy)]
pub struct NoRunRecords;

impl RunLookup for NoRunRecords {
    fn run_for_pr<'a>(
        &'a self,
        _repo: &'a RepoId,
        _pr: u64,
    ) -> BoxFuture<'a, Result<Option<RunRecord>, PortError>> {
        Box::pin(async {
            Err(PortError::Unavailable(format!(
                "{DATABASE_URL_VAR} is required to find the run behind a pull request"
            )))
        })
    }
}

/// Loom has no approvals before P07: no pull request is approved.
#[derive(Debug, Clone, Copy)]
pub struct NoApprovals;

impl ApprovalLookup for NoApprovals {
    fn approved<'a>(
        &'a self,
        _repo: &'a RepoId,
        _pr: u64,
        _head_sha: &'a str,
    ) -> BoxFuture<'a, Result<bool, PortError>> {
        Box::pin(async { Ok(false) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use loom_core::state::ItemRef;

    fn story(key: &str, component: &str, status: StoryStatus) -> ItemSnapshot {
        ItemSnapshot {
            item: ItemRef {
                project: "p".into(),
                kind: ItemKind::Story,
                key: key.into(),
                component: component.into(),
                epic: None,
            },
            status: ItemStatus::Story(status),
        }
    }

    // AC: TU-06.2
    #[test]
    fn only_merged_stories_of_the_component_count() {
        let items = [
            story("A-1", "a", StoryStatus::Merged),
            story("A-2", "a", StoryStatus::Queued),
            story("B-1", "b", StoryStatus::Merged),
        ];
        let keys = merged_keys(&items, "a");
        assert_eq!(keys.into_iter().collect::<Vec<_>>(), ["A-1"]);
    }

    // AC: TU-06.3
    #[tokio::test]
    async fn without_a_database_the_run_lookup_errors_and_no_pr_is_approved()
    -> Result<(), PortError> {
        let repo: RepoId = "a/b".parse().map_err(|_| PortError::Fake("repo".into()))?;
        let err = NoRunRecords.run_for_pr(&repo, 1).await.unwrap_err();
        assert!(err.to_string().contains(DATABASE_URL_VAR), "{err}");
        assert!(!NoApprovals.approved(&repo, 1, "abc").await?);
        Ok(())
    }
}
