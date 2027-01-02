//! A clone Loom owns, read through git (T5).
//!
//! Everything is read from git objects, never from a work tree: `core.autocrlf`, untracked files
//! and local edits cannot change what a commit says. The clone is bare, so it has no work tree.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};

use loom_run::git;
use loom_run::git_auth::GitAuth;

use super::RepoId;
use crate::GateError;

/// A path that differs between two commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The path, repo-relative with `/`.
    pub path: String,
    /// How it changed.
    pub kind: ChangeKind,
}

/// How a path changed. A rename is two changes: the old path `Deleted`, the new one `Added`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    /// The path is new.
    Added,
    /// The path's content (or type) changed.
    Modified,
    /// The path is gone.
    Deleted,
}

/// A commit: its full sha and its message, trimmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    /// The full sha.
    pub sha: String,
    /// The whole message, without trailing whitespace.
    pub message: String,
}

/// A clone, read through git.
#[derive(Debug, Clone)]
pub struct Checkout {
    path: PathBuf,
    /// How git signs in to `origin`.
    auth: GitAuth,
    /// What every local git command here may take: the objects may be a worker's or a PR's.
    caps: git::Caps,
}

impl Checkout {
    /// The checkout of an existing repository at `path` (bare or not), as it is, which git reaches
    /// the `origin` of with the machine's own credentials.
    #[must_use]
    pub fn at(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            auth: GitAuth::ambient(),
            caps: LISTING_CAPS,
        }
    }

    /// The folder of the repository.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The clone of `component` in `<data_dir>/clones/<component>`: opened when it is there,
    /// otherwise cloned (bare) from `url`. An opened clone whose `origin` is not `url` (the
    /// component's repository moved) is pointed at `url`. Git signs in to it with `auth`, here and in
    /// later fetches; nothing of a token is kept in the clone.
    ///
    /// # Errors
    /// [`GateError`] when the folder can't be made, the token is not set or git fails.
    pub async fn open_or_clone(
        data_dir: &Path,
        component: &str,
        url: &str,
        auth: &GitAuth,
    ) -> Result<Self, GateError> {
        check_component(component)?;
        let path = data_dir.join("clones").join(component);
        Self::open_or_clone_at(path, component, url, auth).await
    }

    /// The clone of the GitHub repository `repo`, for a command without a planning repo, in
    /// `<data_dir>/github/<owner>/<name>`: apart from the components' clones, so no repository
    /// shares a folder with a component or another repository. Opened or cloned as
    /// [`Checkout::open_or_clone`] does.
    ///
    /// # Errors
    /// [`GateError`] when the owner or name is no folder name, the folder can't be made or git
    /// fails.
    pub async fn open_or_clone_repo(
        data_dir: &Path,
        repo: &RepoId,
        url: &str,
        auth: &GitAuth,
    ) -> Result<Self, GateError> {
        check_component(&repo.owner)?;
        check_component(&repo.name)?;
        let path = data_dir.join("github").join(&repo.owner).join(&repo.name);
        Self::open_or_clone_at(path, &repo.to_string(), url, auth).await
    }

    /// Opens the clone at `path`, pointing its `origin` at `url`, or clones `url` there.
    async fn open_or_clone_at(
        path: PathBuf,
        label: &str,
        url: &str,
        auth: &GitAuth,
    ) -> Result<Self, GateError> {
        let checkout = Self {
            auth: auth.clone(),
            ..Self::at(path)
        };
        if checkout.path.join("HEAD").is_file() {
            // The URL as configured: `url.<base>.insteadOf` rewrites apply to it alike.
            let origin = checkout
                .git(&["config", "--get", "remote.origin.url"])
                .await?;
            if origin != url {
                tracing::info!(
                    clone = label,
                    "the repository moved: pointing the clone at it"
                );
                checkout
                    .git(&["remote", "set-url", "--", "origin", url])
                    .await?;
            }
            return Ok(checkout);
        }
        if let Some(parent) = checkout.path.parent() {
            std::fs::create_dir_all(parent).map_err(|source| GateError::Io {
                path: parent.display().to_string(),
                source,
            })?;
        }
        tracing::info!(clone = label, "cloning the repository");
        let args: [&OsStr; 6] = [
            "clone".as_ref(),
            "--bare".as_ref(),
            "--quiet".as_ref(),
            "--".as_ref(),
            url.as_ref(),
            checkout.path.as_os_str(),
        ];
        auth.network(None, &args, git::CLONE_LIMIT).await?;
        Ok(checkout)
    }

    /// Fetches `refspecs` from `origin`; with none, every branch into `refs/remotes/origin/`.
    ///
    /// # Errors
    /// [`GateError`] when git fails.
    pub async fn fetch(&self, refspecs: &[&str]) -> Result<(), GateError> {
        if let Some(bad) = refspecs.iter().find(|r| r.is_empty() || r.starts_with('-')) {
            return Err(GateError::BadRefspec((*bad).to_owned()));
        }
        let mut args: Vec<&OsStr> = vec!["fetch".as_ref(), "--quiet".as_ref(), "origin".as_ref()];
        if refspecs.is_empty() {
            args.push("+refs/heads/*:refs/remotes/origin/*".as_ref());
        }
        args.extend(refspecs.iter().map(|r| OsStr::new(*r)));
        self.auth
            .network(Some(&self.path), &args, git::FETCH_LIMIT)
            .await?;
        Ok(())
    }

    /// The commit the branch `branch` of `origin` points at now; `None` when it has no such branch.
    ///
    /// # Errors
    /// [`GateError`] when git can't ask the remote.
    pub async fn remote_tip(&self, branch: &str) -> Result<Option<String>, GateError> {
        Ok(self.auth.tip(Some(&self.path), "origin", branch).await?)
    }

    /// The full sha of the commit `rev` names.
    ///
    /// # Errors
    /// [`GateError`] when `rev` is no commit.
    pub async fn resolve(&self, rev: &str) -> Result<String, GateError> {
        check_rev(rev)?;
        Ok(self
            .git(&[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{rev}^{{commit}}"),
            ])
            .await?)
    }

    /// The best common ancestor of `a` and `b`.
    ///
    /// # Errors
    /// [`GateError`] when there is none.
    pub async fn merge_base(&self, a: &str, b: &str) -> Result<String, GateError> {
        check_rev(a)?;
        check_rev(b)?;
        Ok(self.git(&["merge-base", a, b]).await?)
    }

    /// The paths that differ between `from` and `to`, sorted by path; renames are not detected.
    ///
    /// # Errors
    /// [`GateError`] when git fails or reports a status this crate doesn't know.
    pub async fn changes(&self, from: &str, to: &str) -> Result<Vec<Change>, GateError> {
        check_rev(from)?;
        check_rev(to)?;
        let raw = self
            .bounded(
                &[
                    "diff",
                    "--name-status",
                    "--no-renames",
                    "-z",
                    from,
                    to,
                    "--",
                ],
                2 * MAX_LISTED,
                MAX_LISTED_BYTES,
            )
            .await?;
        let text = String::from_utf8_lossy(&raw);
        let mut fields = text.split('\0').filter(|f| !f.is_empty());
        let mut changes = Vec::new();
        while let Some(status) = fields.next() {
            let kind = match status.chars().next() {
                Some('A') => ChangeKind::Added,
                Some('M' | 'T') => ChangeKind::Modified,
                Some('D') => ChangeKind::Deleted,
                _ => {
                    return Err(bad_output(
                        "diff --name-status",
                        format!("status `{status}`"),
                    ));
                }
            };
            let path = fields.next().ok_or_else(|| {
                bad_output("diff --name-status", "a status without a path".into())
            })?;
            changes.push(Change {
                path: path.to_owned(),
                kind,
            });
        }
        Ok(changes)
    }

    /// Every file `commit` tracks, repo-relative with `/`.
    ///
    /// # Errors
    /// [`GateError`] when git fails.
    pub async fn files(&self, commit: &str) -> Result<Vec<String>, GateError> {
        check_rev(commit)?;
        let raw = self
            .bounded(
                &["ls-tree", "-r", "-z", "--name-only", commit],
                MAX_LISTED,
                MAX_LISTED_BYTES,
            )
            .await?;
        Ok(String::from_utf8_lossy(&raw)
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect())
    }

    /// The content of the file `path` in `commit`, byte for byte; `None` when `commit` has no
    /// file there (a folder is none).
    ///
    /// The commit may be a worker's or a PR's, so the blob's size is asked first (`cat-file -s`)
    /// and a file over [`MAX_READ_BYTES`] is refused without being read; the read itself runs
    /// under the listings' time and data-memory cap.
    ///
    /// # Errors
    /// [`GateError::FileTooLarge`] for a file over [`MAX_READ_BYTES`]; [`GateError`] when git
    /// fails.
    pub async fn read(&self, commit: &str, path: &str) -> Result<Option<Vec<u8>>, GateError> {
        let Some(id) = self.blob_id(commit, path).await? else {
            return Ok(None);
        };
        let size = self.git(&["cat-file", "-s", &id]).await?;
        let size: u64 = size
            .parse()
            .map_err(|_| bad_output("cat-file -s", format!("size `{size}`")))?;
        if size > MAX_READ_BYTES {
            return Err(GateError::FileTooLarge {
                path: path.to_owned(),
                size,
                cap: MAX_READ_BYTES,
            });
        }
        let args = ["cat-file", "blob", id.as_str()].map(OsStr::new);
        Ok(Some(
            git::run_capped_with(Some(&self.path), &args, git::Input::default(), self.caps).await?,
        ))
    }

    /// The id of the blob at `path` in `commit`; `None` when `commit` has no file there.
    ///
    /// # Errors
    /// [`GateError`] when git fails.
    pub async fn blob_id(&self, commit: &str, path: &str) -> Result<Option<String>, GateError> {
        check_rev(commit)?;
        let raw = self
            .git_bytes(&["ls-tree", "-z", commit, "--", path])
            .await?;
        let text = String::from_utf8_lossy(&raw);
        // `<mode> SP <type> SP <id> TAB <path>`, one entry per path that matches.
        for entry in text.split('\0').filter(|e| !e.is_empty()) {
            let Some((meta, name)) = entry.split_once('\t') else {
                return Err(bad_output("ls-tree", format!("entry `{entry}`")));
            };
            let mut meta = meta.split(' ');
            if let (Some(_mode), Some("blob"), Some(id)) = (meta.next(), meta.next(), meta.next())
                && name == path
            {
                return Ok(Some(id.to_owned()));
            }
        }
        Ok(None)
    }

    /// The commits reachable from `to` but not from `from`, oldest first, without merge commits
    /// (more than one parent): the contract's R8 does not judge a merge of the base into a PR
    /// (decision 0041).
    ///
    /// # Errors
    /// [`GateError`] when git fails.
    pub async fn commits(&self, from: &str, to: &str) -> Result<Vec<CommitInfo>, GateError> {
        check_rev(from)?;
        check_rev(to)?;
        self.log(&["--reverse", "--no-merges", &format!("{from}..{to}")])
            .await
    }

    /// The last `n` commits up to `rev`, newest first.
    ///
    /// # Errors
    /// [`GateError`] when git fails.
    pub async fn last_commits(&self, rev: &str, n: usize) -> Result<Vec<CommitInfo>, GateError> {
        check_rev(rev)?;
        self.log(&["-n", &n.to_string(), rev]).await
    }

    async fn log(&self, selection: &[&str]) -> Result<Vec<CommitInfo>, GateError> {
        let mut args = vec!["log", "-z", "--format=%H%x1f%B"];
        args.extend_from_slice(selection);
        args.push("--");
        let raw = self.bounded(&args, MAX_LISTED, MAX_LOG_BYTES).await?;
        let text = String::from_utf8_lossy(&raw);
        text.split('\0')
            .filter(|c| !c.trim().is_empty())
            .map(|commit| {
                let (sha, message) = commit
                    .split_once('\u{1f}')
                    .ok_or_else(|| bad_output("log", "a commit without a message".into()))?;
                Ok(CommitInfo {
                    sha: sha.trim().to_owned(),
                    message: message.trim_end().to_owned(),
                })
            })
            .collect()
    }

    /// `git <args>` under the time and data-memory cap (H5); its stdout, trimmed.
    async fn git(&self, args: &[&str]) -> Result<String, git::GitError> {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        git::run_capped(Some(&self.path), &args, self.caps).await
    }

    /// `git <args>` for a listing whose size the data decides (a PR's or a run's commits): at
    /// most `records` NUL-ended records and `bytes` bytes, read as they come, under a time and
    /// data-memory cap. Over either, or past the time, is [`GateError::TooLarge`].
    async fn bounded(
        &self,
        args: &[&str],
        records: usize,
        bytes: u64,
    ) -> Result<Vec<u8>, GateError> {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        let bound = git::Bound {
            records,
            bytes,
            separator: 0,
        };
        match git::run_capped_bounded(Some(&self.path), &args, self.caps, bound).await {
            Ok(git::Bounded::Complete(out)) => Ok(out),
            Ok(git::Bounded::Over) => Err(GateError::TooLarge(format!(
                "`git {}` lists more than {records} entries or {bytes} bytes",
                args.first()
                    .map(|a| a.to_string_lossy())
                    .unwrap_or_default()
            ))),
            Err(git::GitError::TimedOut { limit, .. }) => Err(GateError::TooLarge(format!(
                "a listing did not end within {limit:?}"
            ))),
            Err(other) => Err(other.into()),
        }
    }

    /// `git <args>` under the same cap; its stdout as it is.
    pub(super) async fn git_bytes(&self, args: &[&str]) -> Result<Vec<u8>, git::GitError> {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        git::run_capped_with(Some(&self.path), &args, git::Input::default(), self.caps).await
    }
}

/// The most bytes [`Checkout::read`] reads of one file: a source file is far smaller, and a
/// file over it is refused unread ([`GateError::FileTooLarge`]).
pub const MAX_READ_BYTES: u64 = 16 * 1024 * 1024;
/// The most entries (paths, commits) a listing gives before it is [`GateError::TooLarge`].
const MAX_LISTED: usize = 100_000;
/// The most bytes a listing of paths gives: a path git allows and its status, per entry.
const MAX_LISTED_BYTES: u64 = (MAX_LISTED as u64 + 1) * (4096 + 128);
/// The most bytes a listing of commits with their messages gives.
const MAX_LOG_BYTES: u64 = 256 * 1024 * 1024;
/// The time and data-memory cap of a local git command.
const LISTING_CAPS: git::Caps = git::Caps {
    time: git::FETCH_LIMIT,
    data_bytes: 2 * 1024 * 1024 * 1024,
};

/// A revision that git could take for an option is refused.
pub(super) fn check_rev(rev: &str) -> Result<(), GateError> {
    if rev.is_empty() || rev.starts_with('-') {
        return Err(GateError::BadRevision(rev.to_owned()));
    }
    Ok(())
}

/// A component name that stays one folder level under `clones/`.
fn check_component(name: &str) -> Result<(), GateError> {
    let mut parts = Path::new(name).components();
    let one_normal = matches!(
        (parts.next(), parts.next()),
        (Some(Component::Normal(part)), None) if part == OsStr::new(name)
    );
    // `:` is a drive prefix (`C:x`) or an NTFS stream (`a:b`) on Windows.
    if !one_normal || name.contains([':', '/', '\\']) {
        return Err(GateError::BadComponent(name.to_owned()));
    }
    Ok(())
}

fn bad_output(command: &str, detail: String) -> GateError {
    GateError::Output {
        command: format!("git {command}"),
        detail,
    }
}

// The data-memory cap is Linux' (`loom_run::git`).
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    // H5: no read of a repository that may hold a worker's objects runs without its cap: under
    // one that no git can live with, every command fails that works under the real one.
    #[tokio::test]
    async fn every_local_git_command_runs_under_the_cap() {
        let dir = tempfile::tempdir().expect("tempdir");
        let git = |args: &'static [&'static str]| git::run_str(Some(dir.path()), args);
        git(&["init", "-q"]).await.expect("init");
        std::fs::write(dir.path().join("a"), "a").expect("file");
        git(&["add", "a"]).await.expect("add");
        let commit = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.test",
            "commit",
            "-qm",
            "a",
        ];
        git::run_str(Some(dir.path()), &commit)
            .await
            .expect("commit");
        let free = Checkout::at(dir.path());
        let starved = Checkout {
            caps: git::Caps {
                data_bytes: 1,
                ..LISTING_CAPS
            },
            ..free.clone()
        };
        for (checkout, works) in [(free, true), (starved, false)] {
            assert_eq!(checkout.resolve("HEAD").await.is_ok(), works);
            assert_eq!(checkout.merge_base("HEAD", "HEAD").await.is_ok(), works);
            assert_eq!(checkout.blob_id("HEAD", "a").await.is_ok(), works);
            assert_eq!(checkout.files("HEAD").await.is_ok(), works);
            assert_eq!(checkout.last_commits("HEAD", 1).await.is_ok(), works);
        }
    }
}
