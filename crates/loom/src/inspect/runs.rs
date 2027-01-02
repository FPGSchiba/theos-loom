//! The refs of a run in an inspection repository, `refs/runs/<run id>/*`: their names, the pinned
//! base and the removal of what a run no longer needs (spec P05 §11.4).
//!
//! `start` is the run's base commit, pinned before its worker starts: a capture's bundle needs it,
//! and by then the mirror may be gone. `head` and `snapshot` are what the capture brought, `base` the
//! default branch as the verdict saw it, `made` Loom's own commit (`super::made_ref`).

use std::collections::HashSet;
use std::path::Path;

use loom_core::run::RunId;
use loom_run::capture::Manifest;
use loom_run::git::{self, Caps, FETCH_LIMIT, GitError};
use loom_run::locks;

use super::{CHECK_CAPS, InspectError, InspectRepo, RunRefs};

/// Where every run's refs are.
const RUNS: &str = "refs/runs/";

/// The ref of `run`'s head in an inspection repository.
#[must_use]
pub fn head_ref(run: RunId) -> String {
    format!("{RUNS}{run}/head")
}

/// The ref of `run`'s snapshot in an inspection repository.
#[must_use]
pub fn snapshot_ref(run: RunId) -> String {
    format!("{RUNS}{run}/snapshot")
}

/// The ref of the commit `run` started from.
#[must_use]
pub fn start_ref(run: RunId) -> String {
    format!("{RUNS}{run}/start")
}

/// The ref of the default branch as it was on GitHub when `run` was judged. It is the run's own, so
/// that another run's verdict can't move it under this one.
#[must_use]
pub fn base_ref(run: RunId) -> String {
    format!("{RUNS}{run}/base")
}

impl InspectRepo {
    /// Fetches the commit `base` from the repository's P03 mirror at `mirror`
    /// (`loom_run::workspace::mirror_path`) as [`start_ref`] of `run`. Holds this repository's lock
    /// and the mirror's, so no run's fetch changes the mirror meanwhile.
    ///
    /// # Errors
    /// [`InspectError::Git`] when the fetch fails, or the mirror or the commit does not exist.
    pub async fn pin_start(
        &self,
        run: RunId,
        mirror: &Path,
        base: &str,
    ) -> Result<(), InspectError> {
        let _repo = self.lock().await;
        let _mirror = locks::lock(mirror).await;
        let pin = format!("+{base}:{}", start_ref(run));
        let args = [
            "--git-dir".as_ref(),
            self.path.as_os_str(),
            "fetch".as_ref(),
            "--quiet".as_ref(),
            "--no-tags".as_ref(),
            "--no-write-fetch-head".as_ref(),
            "--no-auto-maintenance".as_ref(),
            "--".as_ref(),
            mirror.as_os_str(),
            pin.as_ref(),
        ];
        git::run_network(None, &args, FETCH_LIMIT).await?;
        Ok(())
    }

    /// Whether `run`'s base commit `base` is pinned here, the commit itself and not only the ref.
    ///
    /// # Errors
    /// [`InspectError::Git`] when git fails.
    pub async fn has_start(&self, run: RunId, base: &str) -> Result<bool, InspectError> {
        let pinned = self.commit_at(&start_ref(run)).await?;
        Ok(pinned.is_some_and(|sha| sha == base))
    }

    /// The run's two commits that an earlier [`InspectRepo::fetch_bundle`] of the capture with this
    /// `manifest` left here; `None` when they are not both here, or not that capture's.
    ///
    /// # Errors
    /// [`InspectError::Git`] when git fails.
    pub async fn refs_of(&self, manifest: &Manifest) -> Result<Option<RunRefs>, InspectError> {
        let head = self.commit_at(&head_ref(manifest.run)).await?;
        let snapshot = self.commit_at(&snapshot_ref(manifest.run)).await?;
        Ok(match (head, snapshot) {
            (Some(head), Some(snapshot))
                if head == manifest.head && snapshot == manifest.snapshot =>
            {
                Some(RunRefs { head, snapshot })
            }
            _ => None,
        })
    }

    /// Deletes what a capture of `run` brought ([`head_ref`], [`snapshot_ref`]), so that it can be
    /// fetched again; its pinned base stays. Holds this repository's lock.
    ///
    /// # Errors
    /// [`InspectError::Git`] when git fails.
    pub async fn drop_capture(&self, run: RunId) -> Result<(), InspectError> {
        let _guard = self.lock().await;
        self.delete_capture(run).await
    }

    /// Deletes `run`'s refs (`refs/runs/<run id>/*`) once the run is closed. Holds this
    /// repository's lock. Deleting the refs of a run that has none is no error.
    ///
    /// # Errors
    /// [`InspectError::Git`] when git fails.
    pub async fn drop_run(&self, run: RunId) -> Result<(), InspectError> {
        let _guard = self.lock().await;
        for reference in self.refs_under(&format!("{RUNS}{run}/")).await? {
            self.git(&["update-ref", "-d", &reference]).await?;
        }
        Ok(())
    }

    /// Deletes the refs of every run that is not in `keep`, for the sweep after a restart, and checks
    /// that the repository has every object of the kept ones. Holds this repository's lock.
    ///
    /// # Errors
    /// [`InspectError::Config`] when an object is gone; [`InspectError::Git`] when git fails.
    pub async fn drop_all_but(&self, keep: &HashSet<RunId>) -> Result<(), InspectError> {
        let kept: HashSet<String> = keep.iter().map(ToString::to_string).collect();
        let _guard = self.lock().await;
        let mut left = Vec::new();
        for reference in self.refs_under(RUNS).await? {
            let run = reference
                .strip_prefix(RUNS)
                .and_then(|rest| rest.split('/').next());
            if run.is_some_and(|run| kept.contains(run)) {
                left.push(reference);
            } else {
                self.git(&["update-ref", "-d", &reference]).await?;
            }
        }
        if left.is_empty() {
            return Ok(());
        }
        let left: Vec<&str> = left.iter().map(String::as_str).collect();
        self.check_whole(&left).await
    }

    /// [`InspectRepo::drop_capture`] for a caller that holds the lock.
    pub(super) async fn delete_capture(&self, run: RunId) -> Result<(), InspectError> {
        for reference in [head_ref(run), snapshot_ref(run)] {
            self.git(&["update-ref", "-d", &reference]).await?;
        }
        Ok(())
    }

    /// Whether a capture of `run` left a ref here.
    pub(super) async fn has_capture(&self, run: RunId) -> Result<bool, InspectError> {
        Ok(self.sha_of(&head_ref(run)).await?.is_some()
            || self.sha_of(&snapshot_ref(run)).await?.is_some())
    }

    /// Checks that the repository has `revs` and everything they reach, as git itself checks a fetch.
    ///
    /// # Errors
    /// [`InspectError::Config`] when an object is gone; [`InspectError::Git`] when git does not run or
    /// not end.
    pub(super) async fn check_whole(&self, revs: &[&str]) -> Result<(), InspectError> {
        let args = [&["rev-list", "--objects", "--quiet"], revs, &["--"]].concat();
        let caps = Caps {
            time: FETCH_LIMIT,
            ..CHECK_CAPS
        };
        match git::run_capped(None, &self.args(&args), caps).await {
            Ok(_) => Ok(()),
            Err(error @ GitError::Failed { .. }) => {
                Err(InspectError::Config(format!("it lost an object: {error}")))
            }
            Err(error) => Err(error.into()),
        }
    }

    /// The commit `reference` holds; `None` when it does not exist, or names one that is not here.
    async fn commit_at(&self, reference: &str) -> Result<Option<String>, GitError> {
        let Some(sha) = self.sha_of(reference).await? else {
            return Ok(None);
        };
        let commit = format!("{sha}^{{commit}}");
        match self.git(&["cat-file", "-e", &commit]).await {
            Ok(_) => Ok(Some(sha)),
            Err(GitError::Failed { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// The sha `reference` holds; `None` when it does not exist.
    async fn sha_of(&self, reference: &str) -> Result<Option<String>, GitError> {
        let listed = self
            .git(&["for-each-ref", "--format=%(objectname)", reference])
            .await?;
        Ok(listed.lines().next().map(str::to_owned))
    }

    /// The refs under `prefix`, which ends with a `/`.
    async fn refs_under(&self, prefix: &str) -> Result<Vec<String>, GitError> {
        let listed = self
            .git(&["for-each-ref", "--format=%(refname)", prefix])
            .await?;
        Ok(listed.lines().map(str::to_owned).collect())
    }
}
