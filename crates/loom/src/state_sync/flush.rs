//! One flush of the state mirror to the planning repo (spec §5.6, steps 2 to 6).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use loom_plan::mirror::{render, render_components};
use loom_store::component::ComponentStore;
use loom_store::state::StateStore;

use super::git_ops::{self, Allowed, STATE_DIR};
use super::interval::remaining;
use super::stories::StoryWork;
use super::{Clock, FlushOutcome, SyncConfig, SyncError};
use crate::git_auth::{AuthError, GitAuth};

/// How many times one flush fetches and pushes after a rejected push, in all.
pub const PUSH_ATTEMPTS: u32 = 5;

/// Mirrors the store's state into `_state/` of the planning repo.
#[derive(Clone)]
pub struct StateSync {
    pub(super) store: StateStore,
    pub(super) config: SyncConfig,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) components: Option<ComponentStore>,
    pub(super) auth: GitAuth,
}

impl StateSync {
    /// A sync of `store` as `config` says, reading time from `clock`.
    #[must_use]
    pub fn new(store: StateStore, config: SyncConfig, clock: Arc<dyn Clock>) -> Self {
        Self {
            store,
            config,
            clock,
            components: None,
            auth: GitAuth::ambient(),
        }
    }

    /// Signs in to the planning repo's remote with `auth` instead of the machine's own
    /// credentials.
    #[must_use]
    pub fn with_auth(mut self, auth: GitAuth) -> Self {
        self.auth = auth;
        self
    }

    /// Widens the sync to component state (spec P06 §5.11): a flush then also renders
    /// `_state/<component>/component.toml`, pushes recorded compliance stories to the planning
    /// repo and drops the passed ones. Nothing else outside `_state/` is ever written.
    #[must_use]
    pub fn with_components(mut self, components: ComponentStore) -> Self {
        self.components = Some(components);
        self
    }

    /// Flushes once: fetch, reset, wait out the interval, render, commit, push.
    ///
    /// A rejected push (Jann pushed meanwhile) starts again at the fetch, up to
    /// [`PUSH_ATTEMPTS`] attempts. Never merges, rebases or forces.
    ///
    /// # Errors
    /// [`SyncError`]: a git failure (also an unreachable remote), an unreadable planning repo, a
    /// repo of another project than the configured one (nothing is committed then), a staged
    /// path outside `_state/`, or [`SyncError::PushRejected`].
    pub async fn flush(&self) -> Result<FlushOutcome, SyncError> {
        for attempt in 1..=PUSH_ATTEMPTS {
            match self.attempt().await {
                Err(SyncError::PushRejected { .. }) => {
                    tracing::warn!(attempt, "the push was rejected; fetching again");
                }
                other => return other,
            }
        }
        Err(SyncError::PushRejected {
            attempts: PUSH_ATTEMPTS,
        })
    }

    /// One pass; `PushRejected` when the remote refused the push.
    async fn attempt(&self) -> Result<FlushOutcome, SyncError> {
        let SyncConfig {
            clone,
            remote,
            branch,
            ..
        } = &self.config;
        git_ops::fetch(&self.auth, clone, remote).await?;
        #[cfg(feature = "failpoints")]
        fail::fail_point!("sync.fetched");
        git_ops::reset_hard(clone, remote, branch).await?;
        #[cfg(feature = "failpoints")]
        fail::fail_point!("sync.reset");
        if self.wait_interval().await? {
            // The remote may have moved while the sync waited.
            git_ops::fetch(&self.auth, clone, remote).await?;
            #[cfg(feature = "failpoints")]
            fail::fail_point!("sync.fetched");
            git_ops::reset_hard(clone, remote, branch).await?;
            #[cfg(feature = "failpoints")]
            fail::fail_point!("sync.reset");
        }

        let repo = loom_plan::read(clone)?;
        // `render` yields nothing for a repo without a readable `loom.toml`; writing that would
        // wipe `_state/`, so a repo that is not this project's is an error, not an empty state.
        let found = repo.settings.as_ref().map(|s| s.project.id.clone());
        if found.as_deref() != Some(self.config.project.as_str()) {
            return Err(SyncError::ProjectMismatch {
                expected: self.config.project.clone(),
                found,
            });
        }
        let items = self.store.snapshot(&self.config.project).await?;
        let mut rendered = render(&items, &repo);
        let mut work = StoryWork::default();
        let mut allowed = Allowed::default();
        if let Some(components) = &self.components {
            let snapshots = components.snapshot(&self.config.project).await?;
            rendered.extend(render_components(&snapshots, &repo));
            (work, allowed) = StoryWork::plan(components, &self.config.project, clone).await?;
        }
        git_ops::check_allowed(
            &rendered.keys().cloned().collect::<Vec<_>>(),
            &Allowed::default(),
        )?;
        write_state(clone, &rendered)?;
        work.write(clone)?;
        #[cfg(feature = "failpoints")]
        fail::fail_point!("sync.written");

        git_ops::stage_state(clone, &work.paths()).await?;
        #[cfg(feature = "failpoints")]
        fail::fail_point!("sync.staged");
        let staged = git_ops::staged_paths(clone).await?;
        git_ops::check_allowed(&staged, &allowed)?;
        if staged.is_empty() {
            self.record_stories(&work, false).await?;
            return Ok(FlushOutcome::Unchanged);
        }
        let files = staged.len();
        let commit = git_ops::commit(clone, files, self.clock.now(), &work.notes()).await?;
        #[cfg(feature = "failpoints")]
        fail::fail_point!("sync.committed");
        match git_ops::push(&self.auth, clone, remote, branch).await {
            Ok(()) => {
                #[cfg(feature = "failpoints")]
                fail::fail_point!("sync.pushed");
                self.record_stories(&work, true).await?;
                tracing::info!(%commit, files, "mirrored the state");
                Ok(FlushOutcome::Committed { commit, files })
            }
            Err(AuthError::Git(error)) if git_ops::is_rejection(&error) => {
                Err(SyncError::PushRejected { attempts: 1 })
            }
            Err(error) => Err(error.into()),
        }
    }

    /// Records in the store what the flush found or did about compliance stories.
    async fn record_stories(&self, work: &StoryWork, pushed: bool) -> Result<(), SyncError> {
        match &self.components {
            Some(components) => work.record(components, &self.config.clone, pushed).await,
            None => Ok(()),
        }
    }

    /// Waits until the interval has passed since the last `_state/` commit on the remote;
    /// `true` when it waited (R-q: read from git, so a restart keeps the one-a-minute rule).
    async fn wait_interval(&self) -> Result<bool, SyncError> {
        let SyncConfig {
            clone,
            remote,
            branch,
            interval,
            ..
        } = &self.config;
        let last = git_ops::last_state_commit(clone, remote, branch).await?;
        let wait = remaining(last, self.clock.now(), *interval);
        if wait.is_zero() {
            return Ok(false);
        }
        tracing::debug!(?wait, "waiting out the interval");
        self.clock.sleep(wait).await;
        Ok(true)
    }
}

/// Replaces `_state/` of the clone with `files` (repo-relative `/` paths to text).
fn write_state(clone: &Path, files: &BTreeMap<String, String>) -> Result<(), SyncError> {
    match std::fs::remove_dir_all(clone.join(STATE_DIR)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    for (path, text) in files {
        let target = clone.join(path);
        std::fs::create_dir_all(target.parent().unwrap_or(clone))?;
        std::fs::write(target, text)?;
    }
    Ok(())
}
