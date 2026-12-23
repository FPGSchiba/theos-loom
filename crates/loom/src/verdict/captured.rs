//! [`CapturedView`]: the role checks' [`RepoView`] on Loom's side (decision 0058, spec §10.4).
//!
//! Loom never runs git in a worker's clone and never reads a file from it. A run reaches Loom as a
//! capture: its bundle is in Loom's inspection repository under `refs/runs/<id>/{head,snapshot}`
//! ([`InspectRepo::fetch_bundle`]), and its logs are in the capture folder. This view reads only
//! those:
//!
//! - **head** is the run's head ref; **clean** is "head and the snapshot have equal trees";
//! - a document is a blob (`cat-file`), capped at `max_document_bytes`; **committed** is "the blob
//!   is the same at head and in the snapshot";
//! - the slicer's added story paths are the diff of the base and the snapshot;
//! - the logs are the capture's copies, read through its no-link reader;
//! - **pushed** is the tip GitHub reports for the branch (`Remote::tip`, an `ls-remote` by Loom),
//!   never the clone's tracking ref.
//!
//! The checks are synchronous, so everything that needs GitHub or an export is loaded first, by the
//! async builders ([`CapturedView::with_pr`], [`CapturedView::with_pushed_tip`],
//! [`CapturedView::with_plan_tree`]); a fact never loaded is [`CheckError::NotLoaded`], not a
//! default.
//!
//! **This view blocks.** Every read runs a `git` subprocess and waits for it
//! ([`InspectRepo`]'s capped git, `run_capped_blocking`), so a check on it must run on a blocking
//! thread (`tokio::task::spawn_blocking`), never directly on an async executor thread. The
//! verdict's driver (C6) does that.

use std::collections::BTreeSet;
use std::sync::Arc;

use loom_run::capture::manifest::is_sha;
use loom_run::capture::{Capture, CaptureError};
use loom_run::check::{CheckError, PlanTree, PrView, RepoView, Rev, validate_repo_path};
use loom_run::git::GitError;

use crate::inspect::{InspectRepo, RunRefs};
#[cfg(unix)]
use crate::step::{Remote, StepError};

/// The caps a [`CapturedView`] reads under: the server's `[capture]` section.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ViewCaps {
    /// The most a document (a blob) may hold: `max_document_bytes`.
    pub max_document_bytes: u64,
    /// The most a log may hold: `max_log_bytes`.
    pub max_log_bytes: u64,
}

/// A fact that GitHub answers: not yet asked, or the answer (which may be "none").
#[derive(Debug, Clone)]
enum Asked<T> {
    /// The builder did not ask.
    No,
    /// The builder asked and `T` is what came back.
    Yes(Option<T>),
}

impl<T: Clone> Asked<T> {
    fn get(&self, what: &'static str) -> Result<Option<T>, CheckError> {
        match self {
            Self::No => Err(CheckError::NotLoaded(what)),
            Self::Yes(answer) => Ok(answer.clone()),
        }
    }
}

/// A [`RepoView`] of one captured run.
pub struct CapturedView {
    repo: InspectRepo,
    refs: RunRefs,
    capture: Capture,
    max_document_bytes: u64,
    max_log_bytes: u64,
    pr: Asked<PrView>,
    tip: Asked<String>,
    plan: Option<PlanTree>,
}

impl CapturedView {
    /// The view of the run whose refs `refs` (from [`InspectRepo::fetch_bundle`]) are in `repo`
    /// and whose capture folder is `capture`, with the server's caps (`[capture]`).
    #[must_use]
    ///
    /// # Panics
    /// When `caps.max_document_bytes` is over the data cap of Loom's git
    /// ([`crate::inspect::BUNDLE_DATA_BYTES`]): a document that size could not be read, so the
    /// configuration is wrong and the intended cap message would never show.
    pub fn new(repo: InspectRepo, refs: RunRefs, capture: Capture, caps: ViewCaps) -> Self {
        assert!(
            caps.max_document_bytes <= crate::inspect::BUNDLE_DATA_BYTES,
            "max_document_bytes is over the data cap of Loom's git"
        );
        Self {
            repo,
            refs,
            capture,
            max_document_bytes: caps.max_document_bytes,
            max_log_bytes: caps.max_log_bytes,
            pr: Asked::No,
            tip: Asked::No,
            plan: None,
        }
    }

    /// The same view with the run's pull request, which the builder asked GitHub for.
    #[must_use]
    pub fn with_pr(mut self, pr: Option<PrView>) -> Self {
        self.pr = Asked::Yes(pr);
        self
    }

    /// The same view with the tip of the run's branch on the remote (GitHub), as the builder
    /// asked for it; `None` when the remote has no such branch.
    #[must_use]
    pub fn with_tip(mut self, tip: Option<String>) -> Self {
        self.tip = Asked::Yes(tip);
        self
    }

    /// The same view with the tip of `branch` of the repository at `url`, asked now by `remote`
    /// (`ls-remote`).
    ///
    /// # Errors
    /// [`StepError`] when git cannot ask the remote.
    #[cfg(unix)]
    pub async fn with_pushed_tip(
        self,
        remote: &Remote,
        url: &str,
        branch: &str,
    ) -> Result<Self, StepError> {
        Ok(self.with_tip(remote.tip(url, branch).await?))
    }

    /// The same view with the snapshot exported into a folder of Loom's (P06's `export_tree`,
    /// which refuses paths that escape), for the slicer check to read as a planning tree.
    ///
    /// # Errors
    /// [`CheckError`] when the folder cannot be made or the snapshot cannot be exported.
    pub async fn with_plan_tree(mut self) -> Result<Self, CheckError> {
        let dir = tempfile::tempdir().map_err(|source| CheckError::Io {
            what: "cannot make a folder for the planning tree".to_owned(),
            source,
        })?;
        loom_gate::repo::Checkout::at(self.repo.path())
            .export_tree(&self.refs.snapshot, dir.path())
            .await
            .map_err(|e| CheckError::Git(e.to_string()))?;
        let path = dir.path().to_owned();
        self.plan = Some(PlanTree::owning(path, Arc::new(dir)));
        Ok(self)
    }

    fn sha(&self, rev: Rev) -> &str {
        match rev {
            Rev::Head => &self.refs.head,
            Rev::Snapshot => &self.refs.snapshot,
        }
    }

    /// `git <args>` on the inspection repository, as text.
    fn git(&self, args: &[&str]) -> Result<String, CheckError> {
        let bytes = self.git_bytes(args)?;
        Ok(String::from_utf8_lossy(&bytes).trim().to_owned())
    }

    fn git_bytes(&self, args: &[&str]) -> Result<Vec<u8>, CheckError> {
        self.repo
            .git_read(args)
            .map_err(|e| CheckError::Git(e.to_string()))
    }
}

impl RepoView for CapturedView {
    fn head(&self) -> Result<String, CheckError> {
        Ok(self.refs.head.clone())
    }

    fn dirty_paths(&self) -> Result<Vec<String>, CheckError> {
        let listing = self.git_bytes(&[
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
            &self.refs.head,
            &self.refs.snapshot,
        ])?;
        Ok(paths(&listing))
    }

    fn blob_at(&self, rev: Rev, path: &str) -> Result<Option<Vec<u8>>, CheckError> {
        validate_repo_path(path)?;
        let object = format!("{}:{path}", self.sha(rev));
        // `rev-parse --verify --quiet` exits 1, silently, only for a path that is not in the tree;
        // any other failure (a damaged repository, a timeout) is a git error, not a missing file.
        match self
            .repo
            .git_read(&["rev-parse", "--verify", "--quiet", &object])
        {
            Ok(_) => {}
            Err(GitError::Failed { status, stderr, .. })
                if status.code() == Some(1) && stderr.is_empty() =>
            {
                return Ok(None);
            }
            Err(error) => return Err(CheckError::Git(error.to_string())),
        }
        if self.git(&["cat-file", "-t", &object])? != "blob" {
            return Ok(None);
        }
        let size = self.git(&["cat-file", "-s", &object])?;
        if !size
            .parse::<u64>()
            .is_ok_and(|n| n <= self.max_document_bytes)
        {
            return Err(CheckError::DocumentTooBig {
                path: path.to_owned(),
                cap: self.max_document_bytes,
            });
        }
        self.git_bytes(&["cat-file", "blob", &object]).map(Some)
    }

    fn base(&self) -> Result<Option<String>, CheckError> {
        Ok(Some(self.capture.manifest.base.clone()))
    }

    fn added_paths(&self, base: &str) -> Result<BTreeSet<String>, CheckError> {
        if !is_sha(base) {
            return Err(CheckError::Git(format!("the base {base:?} is not a sha")));
        }
        let listing = self.git_bytes(&[
            "diff-tree",
            "-r",
            "-z",
            "--name-only",
            "--diff-filter=A",
            base,
            &self.refs.snapshot,
        ])?;
        Ok(paths(&listing).into_iter().collect())
    }

    fn log_bytes(&self, name: &str) -> Result<Vec<u8>, CheckError> {
        self.capture
            .log_bytes(name, self.max_log_bytes)
            .map_err(|e: CaptureError| CheckError::Log {
                name: name.to_owned(),
                reason: e.to_string(),
            })
    }

    fn pr(&self) -> Result<Option<PrView>, CheckError> {
        self.pr.get("the pull request")
    }

    fn remote_tip(&self) -> Result<Option<String>, CheckError> {
        self.tip.get("the branch's tip on the remote")
    }

    fn plan_tree(&self) -> Result<Result<PlanTree, String>, CheckError> {
        let tree = self
            .plan
            .clone()
            .ok_or(CheckError::NotLoaded("the planning tree"))?;
        Ok(Ok(tree))
    }
}

/// The paths of a `-z` listing.
fn paths(listing: &[u8]) -> Vec<String> {
    listing
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect()
}
