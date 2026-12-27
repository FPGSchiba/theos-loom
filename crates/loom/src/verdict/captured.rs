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

use loom_gate::GateError;
use loom_gate::repo::ExportCaps;

use crate::inspect::{InspectError, InspectRepo, RunRefs};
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
    plan: Option<Result<PlanTree, String>>,
    base_plan: Option<PlanTree>,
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
            base_plan: None,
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

    /// The same view with the snapshot, and the base it is judged against, each exported into a
    /// folder of Loom's (P06's `export_tree`, which refuses paths that escape), for the slicer
    /// check to read as planning trees. An
    /// export is capped (H5): at most `max_bundle_bytes` of files, and
    /// [`ExportCaps::default`]'s file count and time. A snapshot over its caps, or with two paths
    /// that are one file here, is the check's failure, not an error.
    ///
    /// # Errors
    /// [`CheckError`] when a folder cannot be made or git cannot export a tree.
    pub async fn with_plan_tree(mut self) -> Result<Self, CheckError> {
        self.plan = Some(match self.exported(&self.refs.snapshot).await? {
            Ok(tree) => Ok(tree),
            Err(e) => Err(format!(
                "the snapshot cannot be read as a planning tree: {e}"
            )),
        });
        let base = self.exported(&self.capture.manifest.base).await?;
        self.base_plan = Some(base.map_err(|e| CheckError::Git(e.to_string()))?);
        Ok(self)
    }

    /// The commit `rev` in a folder of its own. The inner error is one of the commit's content.
    async fn exported(&self, rev: &str) -> Result<Result<PlanTree, GateError>, CheckError> {
        let dir = tempfile::tempdir().map_err(|source| CheckError::Io {
            what: "cannot make a folder for the planning tree".to_owned(),
            source,
        })?;
        let written = loom_gate::repo::Checkout::at(self.repo.path())
            .export_tree(rev, dir.path(), export_caps(&self.repo))
            .await;
        match written {
            Ok(()) => {
                let path = dir.path().to_owned();
                Ok(Ok(PlanTree::owning(path, Arc::new(dir))))
            }
            Err(e @ (GateError::TooLarge(_) | GateError::PathClash { .. })) => Ok(Err(e)),
            Err(e) => Err(CheckError::Git(e.to_string())),
        }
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

    /// A bounded listing of run data (`InspectRepo::listing_blocking`): over its bound or its time
    /// is [`CheckError::TooLarge`], which fails the run's check.
    fn listing(&self, args: &[&str], what: &str) -> Result<Vec<u8>, CheckError> {
        self.repo
            .listing_blocking(args, 0, what)
            .map_err(|e| match e {
                InspectError::Refused(why) => CheckError::TooLarge(why),
                other => CheckError::Git(other.to_string()),
            })
    }

    /// Lists each of `revs`' trees, bounded and streamed, before anything diffs them: git's diff
    /// queues every path first, so a tree that nests one subtree many times must be refused
    /// before a diff gets to it.
    fn trees_listable(&self, revs: &[&str]) -> Result<(), CheckError> {
        for rev in revs {
            let what = format!("the tree of {rev}");
            self.listing(&["ls-tree", "-r", "-z", "--name-only", rev], &what)?;
        }
        Ok(())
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
        self.trees_listable(&[&self.refs.head, &self.refs.snapshot])?;
        let listing = self.listing(
            &[
                "diff-tree",
                "-r",
                "-z",
                "--name-only",
                "--no-renames",
                &self.refs.head,
                &self.refs.snapshot,
            ],
            "the paths that differ between head and the snapshot",
        )?;
        Ok(paths(&listing))
    }

    fn blob_at(&self, rev: Rev, path: &str) -> Result<Option<Vec<u8>>, CheckError> {
        validate_repo_path(path)?;
        if path.is_empty() {
            return Ok(None);
        }
        // `ls-tree` of a missing path prints nothing and succeeds; of a missing commit it fails
        // (128), which is a git error here, never "the document is absent".
        let listing = self.git_bytes(&["ls-tree", "-z", self.sha(rev), "--", path])?;
        let listing = String::from_utf8_lossy(&listing);
        let Some((meta, name)) = listing
            .split('\0')
            .next()
            .and_then(|entry| entry.split_once('\t'))
        else {
            return Ok(None);
        };
        let mut meta = meta.split(' ');
        let (kind, id) = (meta.nth(1), meta.next());
        let (Some("blob"), Some(id), true) = (kind, id, name == path) else {
            return Ok(None);
        };
        let size = self.git(&["cat-file", "-s", id])?;
        if !size
            .parse::<u64>()
            .is_ok_and(|n| n <= self.max_document_bytes)
        {
            return Err(CheckError::DocumentTooBig {
                path: path.to_owned(),
                cap: self.max_document_bytes,
            });
        }
        self.git_bytes(&["cat-file", "blob", id]).map(Some)
    }

    fn base(&self) -> Result<Option<String>, CheckError> {
        Ok(Some(self.capture.manifest.base.clone()))
    }

    fn added_paths(&self, base: &str) -> Result<BTreeSet<String>, CheckError> {
        if !is_sha(base) {
            return Err(CheckError::Git(format!("the base {base:?} is not a sha")));
        }
        self.trees_listable(&[base, &self.refs.snapshot])?;
        let listing = self.listing(
            &[
                "diff-tree",
                "-r",
                "-z",
                "--name-only",
                "--diff-filter=A",
                base,
                &self.refs.snapshot,
            ],
            "the paths the snapshot adds",
        )?;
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
        self.plan
            .clone()
            .ok_or(CheckError::NotLoaded("the planning tree"))
    }

    fn base_tree(&self, _base: &str) -> Result<PlanTree, CheckError> {
        self.base_plan
            .clone()
            .ok_or(CheckError::NotLoaded("the base's planning tree"))
    }
}

/// The caps of an export of `repo`'s run data (H5): its bundle cap as the bytes, the default
/// file count and time.
#[must_use]
pub fn export_caps(repo: &InspectRepo) -> ExportCaps {
    ExportCaps {
        max_bytes: repo.limits().max_bundle_bytes,
        ..ExportCaps::default()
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
