//! Loom's own repository of each GitHub repository's run data (spec §10.3, decision 0058).
//!
//! A worker's clone is data only: once its worker has started, Loom runs no git in it. What Loom
//! needs from a run reaches it as a capture (`loom_run::capture`), whose `run.bundle` is fetched
//! into a bare **inspection repository** that only Loom makes and configures:
//! `<data_dir>/inspect/<owner>/<name>.git`. Every host-side check reads only this repository and
//! the run's refs `refs/runs/<run id>/{head,snapshot}`.
//!
//! - [`InspectRepo::open`] makes the repository with fsck on every incoming object, no hooks, no
//!   fsmonitor, no attributes, no filters and no alternates, and checks on every open
//!   that it still is so.
//! - [`InspectRepo::refresh_from_mirror`] fetches P03's mirror of the repository as
//!   `refs/heads/*:refs/remotes/origin/*`, so a bundle's prerequisite (the base) is present. Not
//!   the mirror's own `+refs/*:refs/*` with prune: that would delete `refs/runs/*`.
//! - [`InspectRepo::fetch_bundle`] fetches Loom's copy of the bundle (H1), only its two refs
//!   (H6), with fsck (H2) and under a memory and time cap (H5), and checks what it got against
//!   the manifest.
//! - [`InspectRepo::push`] pushes a run's commit from here to the real repository, after checking
//!   what it carries against the run's base and the role's paths (H4, `content`).
//! - [`InspectRepo::commit_folder`] makes Loom's own commit of one folder of an export on top of a
//!   run's head (H11, `commit`): the slicer's keys.
//! - [`InspectRepo::merged_tree`] tells what a merge would make, without making it (`merge`).
//! - [`InspectRepo::drop_run`] deletes a run's refs when its finish is done.
//!
//! Fetches into one inspection repository run one after the other: each holds
//! [`InspectRepo::lock`], a lock of the repository's path shared by the whole process. Anything
//! else that rewrites the repository's objects or refs (a `git gc`, a `maintenance run`) must hold
//! it too. No fetch starts automatic maintenance (`--no-auto-maintenance`): a gc over objects a
//! bundle brought would run outside the caps. Every git that runs on this repository runs under a
//! time and data-memory cap (`loom_run::git::run_capped`), so none holds the lock forever.
//!
//! The lock is keyed by the repository's path as built from `data_dir`: every caller in the
//! process must pass the server's one `data_dir`, spelt the same way (`Config.data_dir`).

mod bundle;
mod commit;
mod content;
mod dropped;
mod host_git;
mod merge;
mod setup;
mod sweep;

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use loom_core::run::RunId;
use loom_gate::repo::RepoId;
use loom_run::capture::manifest::{HEAD_REF, SNAPSHOT_REF, is_sha};
use loom_run::capture::{Capture, CaptureLimits, Manifest};
use loom_run::git::{self, Bound, Bounded, Caps, FETCH_LIMIT, GitError, Input};
use loom_run::locks;
use thiserror::Error;
use tokio::sync::OwnedMutexGuard;

use crate::git_auth::{AuthError, GitAuth};

pub use commit::{FolderCommit, made_ref};
pub use content::{MAX_RANGE_COMMITS, PushLimits, PushPaths};
pub use dropped::Dropped;
pub use host_git::{MIN_GIT, check_host, check_version};
pub use sweep::sweep_runs;

/// The most data memory the git that reads a bundle may hold (H5): the capture container's own
/// memory cap.
pub const BUNDLE_DATA_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// How long the fetch of a bundle may take (H5).
pub const BUNDLE_FETCH_LIMIT: Duration = FETCH_LIMIT;
/// The threads `index-pack` may use on a bundle: each holds its own delta cache, so a bounded
/// count keeps an honest bundle within [`BUNDLE_DATA_BYTES`] on any machine.
const BUNDLE_THREADS: &str = "pack.threads=2";
/// The caps of every other git on this repository: reads of refs and commits, ref updates.
const CHECK_CAPS: Caps = Caps {
    time: Duration::from_secs(30),
    data_bytes: BUNDLE_DATA_BYTES,
};

/// The most records (paths, shas) a listing of run data may give (`InspectRepo::listing`).
pub const MAX_LISTED: usize = 100_000;
/// The most bytes one record of a listing takes: a path git allows and its metadata.
const MAX_RECORD_BYTES: u64 = 4096 + 128;

/// The bound of a listing of at most `records` records ended by `separator`.
fn bound(separator: u8, records: usize) -> Bound {
    Bound {
        records,
        bytes: (records as u64 + 1).saturating_mul(MAX_RECORD_BYTES),
        separator,
    }
}

/// What a bounded listing of `what` gave: over its `records` or its time is a refusal.
fn listed(
    ran: Result<Bounded, GitError>,
    records: usize,
    what: &str,
) -> Result<Vec<u8>, InspectError> {
    match ran {
        Ok(Bounded::Complete(out)) => Ok(out),
        Ok(Bounded::Over) => Err(InspectError::Refused(format!(
            "{what}: more than {records} entries"
        ))),
        Err(GitError::TimedOut { limit, .. }) => Err(InspectError::Refused(format!(
            "git could not list {what} within {limit:?}"
        ))),
        Err(other) => Err(other.into()),
    }
}

/// Set once the host passed [`check_host`] in this process.
static HOST_CHECKED: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();

/// The inspection repository could not be used, or a run's data in it is refused.
#[derive(Debug, Error)]
pub enum InspectError {
    /// A git command of Loom's own failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// A push failed, or its token is missing; the token is scrubbed.
    #[error(transparent)]
    Auth(#[from] AuthError),
    /// A file operation of Loom's own failed.
    #[error("{what} {}: {source}", path.display())]
    Io {
        /// What was being done.
        what: &'static str,
        /// The path involved.
        path: PathBuf,
        /// The operating system's error.
        #[source]
        source: std::io::Error,
    },
    /// The capture's bundle is refused: it is not a regular file within its cap, not a bundle,
    /// its objects fail fsck, or its refs don't agree with the manifest (H1, H2, H6).
    #[error("the bundle is refused: {0}")]
    Bundle(String),
    /// The inspection repository is not as Loom made it.
    #[error("the inspection repository is not as Loom made it: {0}")]
    Config(String),
    /// A push or a commit Loom refuses to make from a run's data, and why: the commit does not
    /// descend from the base, has a merge in its range, or changes a path outside the role's list
    /// (H4). The step blocks the item with this.
    #[error("{0}")]
    Refused(String),
    /// A repository name, rev or branch that Loom does not pass to git.
    #[error("invalid {0}")]
    Name(String),
    /// The host's git is older than [`MIN_GIT`], or its version can't be read (H2).
    #[error(
        "the host's git ({found:?}) is too old: loom serve needs git {}.{} or newer, \
         whose fsck checks bundle fetches",
        MIN_GIT.0,
        MIN_GIT.1
    )]
    HostGit {
        /// What `git version` said.
        found: String,
    },
}

impl InspectError {
    /// Maps an I/O error of `what` on `path`.
    fn io(what: &'static str, path: &Path) -> impl FnOnce(std::io::Error) -> Self {
        let path = path.to_owned();
        move |source| Self::Io { what, path, source }
    }
}

/// A run's two commits in the inspection repository, each checked against the manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRefs {
    /// The sha of `refs/runs/<run id>/head`: the clone's `HEAD`.
    pub head: String,
    /// The sha of `refs/runs/<run id>/snapshot`: the work tree, whose only parent is head.
    pub snapshot: String,
}

/// The ref of `run`'s head in an inspection repository.
#[must_use]
pub fn head_ref(run: RunId) -> String {
    format!("refs/runs/{run}/head")
}

/// The ref of `run`'s snapshot in an inspection repository.
#[must_use]
pub fn snapshot_ref(run: RunId) -> String {
    format!("refs/runs/{run}/snapshot")
}

/// The ref of the default branch as it was on GitHub when `run` was judged. It is the run's own, so
/// that another run's refresh from an older mirror can't move it under the verdict.
#[must_use]
pub fn base_ref(run: RunId) -> String {
    format!("refs/runs/{run}/base")
}

/// Where the inspection repository of `repo` is under `data_dir`.
fn path_of(data_dir: &Path, repo: &RepoId) -> PathBuf {
    data_dir
        .join("inspect")
        .join(&repo.owner)
        .join(format!("{}.git", repo.name))
}

/// Loom's bare inspection repository of one GitHub repository.
#[derive(Debug, Clone)]
pub struct InspectRepo {
    path: PathBuf,
    scratch: PathBuf,
    limits: CaptureLimits,
}

impl InspectRepo {
    /// Opens the inspection repository of `repo` under `data_dir`, making it when it does not
    /// exist yet, and checks that it is as Loom makes it. The bundle cap is
    /// [`CaptureLimits::default`]'s until [`InspectRepo::with_limits`] sets the server's.
    ///
    /// The first open in a process runs [`check_host`], so no caller fetches into a repository
    /// on a git whose fsck skips bundles. Under the lock, the repository's scratch folder
    /// (`<data_dir>/inspect/tmp/<owner>/<name>`) is emptied of copies a crash left.
    ///
    /// # Errors
    /// [`InspectError::HostGit`] (or [`InspectError::Git`]) when the host's git is too old or
    /// can't run under its caps; [`InspectError::Name`] for an owner or name that is no plain
    /// path part;
    /// [`InspectError::Config`] when the repository is not as Loom made it; [`InspectError::Git`]
    /// or [`InspectError::Io`] when making it fails.
    pub async fn open(data_dir: &Path, repo: &RepoId) -> Result<Self, InspectError> {
        for part in [&repo.owner, &repo.name] {
            if part.is_empty()
                || part.starts_with('.')
                || part.contains(['/', '\\', ':'])
                || part.chars().any(char::is_control)
            {
                return Err(InspectError::Name(format!("repository part {part:?}")));
            }
        }
        HOST_CHECKED.get_or_try_init(check_host).await?;
        let root = data_dir.join("inspect");
        let path = path_of(data_dir, repo);
        let made = Self {
            path,
            scratch: root.join("tmp").join(&repo.owner).join(&repo.name),
            limits: CaptureLimits::default(),
        };
        {
            let _guard = made.lock().await;
            if std::fs::symlink_metadata(&made.path).is_err() {
                made.create().await?;
            }
            setup::verify(&made.path).await?;
            made.clear_scratch()?;
        }
        Ok(made)
    }

    /// The same repository, with the server's capture caps (`[capture]`).
    #[must_use]
    pub fn with_limits(mut self, limits: CaptureLimits) -> Self {
        self.limits = limits;
        self
    }

    /// The bare repository's path.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The capture caps this repository reads run data under.
    #[must_use]
    pub fn limits(&self) -> CaptureLimits {
        self.limits
    }

    /// Waits for the lock of this repository: every fetch into it holds it, and so must anything
    /// else that rewrites its objects or refs (`git gc`).
    pub async fn lock(&self) -> OwnedMutexGuard<()> {
        locks::lock(&self.path).await
    }

    /// Removes what the scratch folder holds: copies of bundles a crash left. The caller holds the
    /// lock, so no fetch of this repository is using one.
    fn clear_scratch(&self) -> Result<(), InspectError> {
        match std::fs::remove_dir_all(&self.scratch) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(InspectError::io("remove", &self.scratch)(e)),
        }
    }

    /// Makes the repository in a temporary sibling and moves it into place, so a failure halfway
    /// leaves no half-made repository behind.
    async fn create(&self) -> Result<(), InspectError> {
        let parent = self.path.parent().unwrap_or(&self.path);
        std::fs::create_dir_all(parent).map_err(InspectError::io("create", parent))?;
        let temp = tempfile::Builder::new()
            .prefix(".making-")
            .tempdir_in(parent)
            .map_err(InspectError::io("create", parent))?;
        let made = temp.path().join("repo.git");
        setup::create(&made).await?;
        std::fs::rename(&made, &self.path).map_err(InspectError::io("rename", &made))
    }

    /// Fetches the repository's P03 mirror at `mirror` (`loom_run::workspace::mirror_path`) as
    /// `+refs/heads/*:refs/remotes/origin/*`, pruning only there; `refs/runs/*` stay. Holds this
    /// repository's lock and the mirror's, so no run's fetch changes the mirror meanwhile.
    ///
    /// # Errors
    /// [`InspectError::Git`] when the fetch fails or the mirror does not exist.
    pub async fn refresh_from_mirror(&self, mirror: &Path) -> Result<(), InspectError> {
        let _repo = self.lock().await;
        let _mirror = locks::lock(mirror).await;
        let args = [
            "--git-dir".as_ref(),
            self.path.as_os_str(),
            "fetch".as_ref(),
            "--quiet".as_ref(),
            "--prune".as_ref(),
            "--no-tags".as_ref(),
            "--no-write-fetch-head".as_ref(),
            "--no-auto-maintenance".as_ref(),
            "--".as_ref(),
            mirror.as_os_str(),
            "+refs/heads/*:refs/remotes/origin/*".as_ref(),
        ];
        git::run_network(None, &args, FETCH_LIMIT).await?;
        Ok(())
    }

    /// Fetches the bundle of `capture` into `refs/runs/<run id>/{head,snapshot}` and checks it.
    ///
    /// In this order, under this repository's lock:
    /// 1. the capture's `run.bundle` is opened through no link, must be a regular file within
    ///    `max_bundle_bytes`, and is copied into a temporary file of Loom's whose first line must
    ///    be a v2 or v3 bundle header (H1);
    /// 2. only the copy is fetched, with fsck, under a data-memory and time cap (H2, H5), and only
    ///    [`HEAD_REF`] and [`SNAPSHOT_REF`] are taken (H6): any other ref of the bundle is
    ///    not stored;
    /// 3. the fetched head and snapshot must be the manifest's, the snapshot's only parent must be
    ///    head, and head must descend from the manifest's base (H6).
    ///
    /// When a check after the fetch fails, the run's refs are deleted again. A run is fetched
    /// once: when `refs/runs/<run id>/` already holds a ref, the fetch is refused before anything
    /// is fetched and those refs stay, so the refs a refused fetch deletes are always its own.
    ///
    /// # Errors
    /// [`InspectError::Bundle`] for each check that fails, the fsck included;
    /// [`InspectError::Git`] or [`InspectError::Io`] when Loom's own git or files fail.
    pub async fn fetch_bundle(&self, capture: &Capture) -> Result<RunRefs, InspectError> {
        let manifest = &capture.manifest;
        for (what, sha) in [
            ("base", &manifest.base),
            ("head", &manifest.head),
            ("snapshot", &manifest.snapshot),
        ] {
            if !is_sha(sha) {
                return Err(InspectError::Bundle(format!(
                    "the manifest's {what} {sha:?} is not a sha"
                )));
            }
        }
        let _guard = self.lock().await;
        if !self.run_refs(manifest.run).await?.is_empty() {
            return Err(InspectError::Bundle(format!(
                "run {} was fetched already",
                manifest.run
            )));
        }
        let (source, scratch, max) = (
            capture.clone(),
            self.scratch.clone(),
            self.limits.max_bundle_bytes,
        );
        let copy = tokio::task::spawn_blocking(move || bundle::copy(&source, &scratch, max))
            .await
            .map_err(|e| InspectError::Bundle(format!("the copy did not finish: {e}")))??;
        let fetched = self
            .fetch_copy(
                manifest.run,
                copy.path(),
                (manifest.head == manifest.base).then_some(manifest.base.as_str()),
            )
            .await;
        drop(copy);
        let checked = match fetched {
            Ok(()) => self.check_refs(manifest).await,
            Err(error) => Err(error),
        };
        if checked.is_err()
            && let Err(error) = self.delete_refs(manifest.run).await
        {
            tracing::warn!(%error, run = %manifest.run, "could not delete a refused run's refs");
        }
        checked
    }

    /// Fetches the two refs of the bundle at `copy` into `run`'s refs.
    ///
    /// A run that committed nothing has its head at the base, which the bundle holds only as a
    /// prerequisite (`base..head` is empty, so git leaves `refs/loom/head` out). Then only the
    /// snapshot is fetched and the head ref is set to the base, which the repository must have.
    async fn fetch_copy(
        &self,
        run: RunId,
        copy: &Path,
        base_as_head: Option<&str>,
    ) -> Result<(), InspectError> {
        let head = format!("{HEAD_REF}:{}", head_ref(run));
        let snapshot = format!("{SNAPSHOT_REF}:{}", snapshot_ref(run));
        let refspecs: Vec<&str> = if base_as_head.is_some() {
            vec![&snapshot]
        } else {
            vec![&head, &snapshot]
        };
        let mut args: Vec<&OsStr> = vec![
            "--git-dir".as_ref(),
            self.path.as_os_str(),
            "-c".as_ref(),
            BUNDLE_THREADS.as_ref(),
            "fetch".as_ref(),
            "--quiet".as_ref(),
            "--no-tags".as_ref(),
            "--no-write-fetch-head".as_ref(),
            "--no-auto-maintenance".as_ref(),
            "--".as_ref(),
            copy.as_os_str(),
        ];
        args.extend(refspecs.iter().map(OsStr::new));
        let caps = Caps {
            time: BUNDLE_FETCH_LIMIT,
            data_bytes: BUNDLE_DATA_BYTES,
        };
        match git::run_capped(None, &args, caps).await {
            Ok(_) => {}
            Err(error @ (GitError::Failed { .. } | GitError::TimedOut { .. })) => {
                return Err(InspectError::Bundle(error.to_string()));
            }
            Err(error) => return Err(error.into()),
        }
        if let Some(base) = base_as_head {
            self.git(&["update-ref", &head_ref(run), base])
                .await
                .map_err(|e| {
                    InspectError::Bundle(format!("the base is not in the repository: {e}"))
                })?;
        }
        Ok(())
    }

    /// Checks the fetched refs of `manifest.run` against the manifest.
    async fn check_refs(&self, manifest: &Manifest) -> Result<RunRefs, InspectError> {
        let head = self.commit_of(&head_ref(manifest.run)).await?;
        let snapshot = self.commit_of(&snapshot_ref(manifest.run)).await?;
        for (what, fetched, named) in [
            ("head", &head, &manifest.head),
            ("snapshot", &snapshot, &manifest.snapshot),
        ] {
            if !fetched.eq_ignore_ascii_case(named) {
                return Err(InspectError::Bundle(format!(
                    "the bundle's {what} is {fetched}, the manifest names {named}"
                )));
            }
        }
        let parents = self
            .git(&["rev-list", "--parents", "-n", "1", &snapshot, "--"])
            .await?;
        let parents: Vec<&str> = parents.split_whitespace().skip(1).collect();
        if parents != [head.as_str()] {
            return Err(InspectError::Bundle(format!(
                "the snapshot's parents are {parents:?}, not only head {head}"
            )));
        }
        let descends = self
            .git(&["merge-base", "--is-ancestor", &manifest.base, &head])
            .await;
        if descends.is_err() {
            return Err(InspectError::Bundle(format!(
                "head {head} does not descend from the base {}",
                manifest.base
            )));
        }
        Ok(RunRefs { head, snapshot })
    }

    /// The sha `reference` holds, which must name a commit itself (not a tag of one).
    async fn commit_of(&self, reference: &str) -> Result<String, InspectError> {
        let not_commit = || InspectError::Bundle(format!("{reference} is not a commit"));
        let sha = self
            .git(&["rev-parse", "--verify", "--quiet", reference])
            .await
            .map_err(|_| not_commit())?;
        let kind = self.git(&["cat-file", "-t", &sha]).await?;
        if kind == "commit" {
            Ok(sha)
        } else {
            Err(not_commit())
        }
    }

    /// Deletes `run`'s refs (`refs/runs/<run id>/*`) once its finish is done. Holds this
    /// repository's lock. Deleting the refs of a run that has none is no error.
    ///
    /// # Errors
    /// [`InspectError::Git`] when git fails.
    pub async fn drop_run(&self, run: RunId) -> Result<(), InspectError> {
        let _guard = self.lock().await;
        self.delete_refs(run).await
    }

    /// Deletes the refs of every run (`refs/runs/*`), for the sweep after a restart. Holds this
    /// repository's lock.
    ///
    /// # Errors
    /// [`InspectError::Git`] when git fails.
    pub async fn drop_all_runs(&self) -> Result<(), InspectError> {
        let _guard = self.lock().await;
        let listed = self
            .git(&["for-each-ref", "--format=%(refname)", "refs/runs/"])
            .await?;
        for reference in listed.lines() {
            self.git(&["update-ref", "-d", reference]).await?;
        }
        Ok(())
    }

    /// Deletes every ref under `refs/runs/<run id>/`; the caller holds the lock.
    async fn delete_refs(&self, run: RunId) -> Result<(), InspectError> {
        for reference in self.run_refs(run).await? {
            self.git(&["update-ref", "-d", &reference]).await?;
        }
        Ok(())
    }

    /// The refs under `refs/runs/<run id>/`.
    async fn run_refs(&self, run: RunId) -> Result<Vec<String>, InspectError> {
        let prefix = format!("refs/runs/{run}/");
        let listed = self
            .git(&["for-each-ref", "--format=%(refname)", &prefix])
            .await?;
        Ok(listed.lines().map(str::to_owned).collect())
    }

    /// Pushes `rev` of this repository (such as [`head_ref`] of a run) to the branch `branch` of
    /// the repository at `url`, signed in with `auth` (a token only in git's environment, never
    /// in an argument or a message), and returns the paths it changes against the base. The push
    /// runs here, in Loom's own repository, never in a worker's clone; no hook runs.
    ///
    /// With a `lease` the push may replace what the branch holds, but only while it is at that
    /// commit (`git push --force-with-lease`; an empty one: only while it does not exist).
    ///
    /// Before git pushes anything, `rev` is checked against `limits` ([`InspectRepo::check_push`],
    /// H4): every push Loom makes is limited in what it carries.
    ///
    /// # Errors
    /// [`InspectError::Name`] for a url, rev or branch git would read otherwise than meant;
    /// [`InspectError::Refused`] when `rev` is not within `limits`; [`InspectError::Auth`] when the
    /// token is missing or the push fails.
    pub async fn push(
        &self,
        url: &str,
        rev: &str,
        branch: &str,
        limits: &PushLimits<'_>,
        lease: Option<&str>,
        auth: &GitAuth,
    ) -> Result<Vec<String>, InspectError> {
        if url.is_empty() || url.starts_with('-') {
            return Err(InspectError::Name(format!("repository url {url:?}")));
        }
        if rev.is_empty()
            || rev.starts_with(['-', '+'])
            || rev.contains(|c: char| c == ':' || c.is_whitespace())
        {
            return Err(InspectError::Name(format!("rev {rev:?}")));
        }
        let target = format!("refs/heads/{branch}");
        if branch.is_empty()
            || branch.starts_with('-')
            || self.git(&["check-ref-format", &target]).await.is_err()
        {
            return Err(InspectError::Name(format!("branch {branch:?}")));
        }
        // One sha for the check and the push: a ref that moved in between can't swap the commit.
        let sha = self
            .git(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{rev}^{{commit}}"),
            ])
            .await
            .map_err(|_| InspectError::Name(format!("rev {rev:?}: not a commit here")))?;
        let changed = self.check_push(&sha, limits).await?;
        let spec = format!("{sha}:{target}");
        let lease = lease.map(|at| format!("--force-with-lease={branch}:{at}"));
        let mut args = vec![
            "--git-dir".as_ref(),
            self.path.as_os_str(),
            "push".as_ref(),
            "--quiet".as_ref(),
        ];
        args.extend(lease.as_ref().map(OsStr::new));
        args.extend([OsStr::new(url), OsStr::new(&spec)]);
        auth.network(None, &args, FETCH_LIMIT).await?;
        Ok(changed)
    }

    /// Runs `git <args>` on this repository, under [`CHECK_CAPS`], without waiting on the
    /// runtime: for the synchronous reads of a role check (`verdict::CapturedView`). Returns git's
    /// stdout as it is.
    pub(crate) fn git_read(&self, args: &[&str]) -> Result<Vec<u8>, GitError> {
        let mut all: Vec<&OsStr> = vec!["--git-dir".as_ref(), self.path.as_os_str()];
        all.extend(args.iter().map(OsStr::new));
        git::run_capped_blocking(None, &all, CHECK_CAPS)
    }

    /// Runs `git <args>` on this repository under [`CHECK_CAPS`], for a listing of run data whose
    /// size the data decides: at most [`MAX_LISTED`] records ended by `separator`, read as they
    /// come. Past that, or past its time, git is killed and the listing of `what` is
    /// [`InspectError::Refused`]: a worker's data that Loom will not handle, which blocks the item.
    pub(crate) async fn listing(
        &self,
        args: &[&str],
        separator: u8,
        what: &str,
    ) -> Result<Vec<u8>, InspectError> {
        self.listing_at_most(args, separator, MAX_LISTED, what)
            .await
    }

    /// [`InspectRepo::listing`] with at most `records` records.
    pub(crate) async fn listing_at_most(
        &self,
        args: &[&str],
        separator: u8,
        records: usize,
        what: &str,
    ) -> Result<Vec<u8>, InspectError> {
        let all = self.args(args);
        let ran = git::run_capped_bounded(None, &all, CHECK_CAPS, bound(separator, records)).await;
        listed(ran, records, what)
    }

    /// [`InspectRepo::listing`] for a caller that is not async (the captured view).
    ///
    /// # Errors
    /// As [`InspectRepo::listing`].
    pub(crate) fn listing_blocking(
        &self,
        args: &[&str],
        separator: u8,
        what: &str,
    ) -> Result<Vec<u8>, InspectError> {
        let all = self.args(args);
        let ran =
            git::run_capped_bounded_blocking(None, &all, CHECK_CAPS, bound(separator, MAX_LISTED));
        listed(ran, MAX_LISTED, what)
    }

    /// `--git-dir <this repository> <args>`.
    fn args<'a>(&'a self, args: &'a [&'a str]) -> Vec<&'a OsStr> {
        let mut all: Vec<&OsStr> = vec!["--git-dir".as_ref(), self.path.as_os_str()];
        all.extend(args.iter().map(OsStr::new));
        all
    }

    /// Runs `git <args>` on this repository with `input`, under [`CHECK_CAPS`]; stdout as it is.
    async fn git_with(&self, args: &[&str], input: Input<'_>) -> Result<Vec<u8>, GitError> {
        let mut all: Vec<&OsStr> = vec!["--git-dir".as_ref(), self.path.as_os_str()];
        all.extend(args.iter().map(OsStr::new));
        git::run_capped_with(None, &all, input, CHECK_CAPS).await
    }

    /// Runs `git <args>` on this repository, under [`CHECK_CAPS`].
    async fn git(&self, args: &[&str]) -> Result<String, GitError> {
        let mut all: Vec<&OsStr> = vec!["--git-dir".as_ref(), self.path.as_os_str()];
        all.extend(args.iter().map(OsStr::new));
        git::run_capped(None, &all, CHECK_CAPS).await
    }
}
