//! The workflow kit at its pinned version (spec §5.3 step 3).
//!
//! Each version is cloned once to `<data_dir>/kits/<hash of repository>/<version>`, then its
//! files are made read-only: a run mounts the kit read-only, and nothing edits it on the host.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use thiserror::Error;

use crate::config::{KitRef, RunConfig};
use crate::git::{self, GitError};
use crate::ident::short_hash;
use crate::locks;
use crate::workspace::{WorkspaceError, entries};

/// What a half-made checkout's name ends with.
const PARTIAL: &str = ".partial";

/// The kit could not be prepared.
#[derive(Debug, Error)]
pub enum KitError {
    /// A git command failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// A file operation failed.
    #[error("{what} {path}: {source}")]
    Io {
        /// What was being done.
        what: &'static str,
        /// The path involved.
        path: PathBuf,
        /// The operating system's error.
        #[source]
        source: std::io::Error,
    },
    /// The version would leave the kit directory or be read as a git option.
    #[error("invalid kit version {0:?}")]
    BadVersion(String),
}

/// A checkout of the kit.
#[derive(Debug, Clone)]
pub struct Kit {
    path: PathBuf,
}

impl Kit {
    /// Makes sure the checkout of `kit` exists, cloning it once with `--depth 1`.
    ///
    /// # Errors
    /// [`KitError`] for a bad version, a failed git command or a failed file operation.
    pub async fn prepare(config: &RunConfig, kit: &KitRef) -> Result<Self, KitError> {
        let version = &kit.version;
        let single_component = matches!(
            Path::new(version).components().collect::<Vec<_>>()[..],
            [Component::Normal(_)]
        );
        if !single_component
            || version.starts_with('-')
            || version.ends_with(PARTIAL)
            || version.contains(['/', '\\'])
        {
            return Err(KitError::BadVersion(version.clone()));
        }
        let base = config
            .data_dir
            .join("kits")
            .join(short_hash(&kit.repository));
        let path = base.join(version);
        let _guard = locks::lock(&path).await;
        if path.is_dir() {
            return Ok(Self { path });
        }
        tokio::fs::create_dir_all(&base)
            .await
            .map_err(|source| KitError::Io {
                what: "create",
                path: base.clone(),
                source,
            })?;
        // Clone beside the target and rename, so a crash never leaves a half checkout there.
        let partial = base.join(format!("{version}{PARTIAL}"));
        if partial.exists() {
            remove_dir(&partial).await?;
        }
        clone_partial(&kit.repository, version, &partial, git::CLONE_LIMIT).await?;
        make_read_only(&partial).await?;
        tokio::fs::rename(&partial, &path)
            .await
            .map_err(|source| KitError::Io {
                what: "rename",
                path: partial.clone(),
                source,
            })?;
        Ok(Self { path })
    }

    /// The checkout's directory.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// The half-made checkouts (`kits/<repository>/<version>.partial`) a crash left, for
/// [`Workspace::sweep`](crate::workspace::Workspace::sweep).
pub(crate) async fn partials(config: &RunConfig) -> Result<Vec<PathBuf>, WorkspaceError> {
    let mut found = Vec::new();
    for repository in entries(&config.data_dir.join("kits"), |_| true).await? {
        if repository.is_dir() {
            found.extend(entries(&repository, |name| name.ends_with(PARTIAL)).await?);
        }
    }
    Ok(found)
}

/// Clones `version` of `repository` (`--depth 1`) into `partial`, bounded by git's low-speed
/// limits and `limit` ([`git::run_network`]); on any failure the partial checkout is removed.
async fn clone_partial(
    repository: &str,
    version: &str,
    partial: &Path,
    limit: Duration,
) -> Result<(), KitError> {
    let args = [
        "clone".as_ref(),
        "--quiet".as_ref(),
        "--depth".as_ref(),
        "1".as_ref(),
        "--branch".as_ref(),
        OsStr::new(version),
        "--".as_ref(),
        OsStr::new(repository),
        partial.as_os_str(),
    ];
    if let Err(error) = git::run_network(None, &args, limit).await {
        // Best effort: the error that matters is the clone's.
        let _ = remove_dir(partial).await;
        return Err(error.into());
    }
    Ok(())
}

async fn remove_dir(path: &Path) -> Result<(), KitError> {
    tokio::fs::remove_dir_all(path)
        .await
        .map_err(|source| KitError::Io {
            what: "remove",
            path: path.to_owned(),
            source,
        })
}

/// Marks every file below `root` read-only. Directories stay writable, so the tree can still be
/// deleted on Windows and Unix alike.
async fn make_read_only(root: &Path) -> Result<(), KitError> {
    let owned = root.to_owned();
    match tokio::task::spawn_blocking(move || read_only_tree(&owned)).await {
        Ok(result) => result,
        Err(join) => Err(KitError::Io {
            what: "make read-only",
            path: root.to_owned(),
            source: std::io::Error::other(join),
        }),
    }
}

fn read_only_tree(dir: &Path) -> Result<(), KitError> {
    let io = |what, path: &Path| {
        let path = path.to_owned();
        move |source| KitError::Io { what, path, source }
    };
    for entry in std::fs::read_dir(dir).map_err(io("read", dir))? {
        let entry = entry.map_err(io("read", dir))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(io("stat", &path))?;
        if kind.is_dir() {
            read_only_tree(&path)?;
        } else if kind.is_file() {
            let mut permissions = std::fs::metadata(&path)
                .map_err(io("stat", &path))?
                .permissions();
            permissions.set_readonly(true);
            std::fs::set_permissions(&path, permissions).map_err(io("chmod", &path))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_stalled_kit_clone_times_out_and_leaves_no_partial() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = silent.local_addr().expect("addr").port();
        let url = format!("http://127.0.0.1:{port}/kit.git");
        let partial = tmp.path().join("v1.partial");

        let cloned = tokio::time::timeout(
            Duration::from_secs(30),
            clone_partial(&url, "v1", &partial, Duration::from_secs(2)),
        )
        .await
        .expect("the clone ends within its limit");

        assert!(
            matches!(cloned, Err(KitError::Git(GitError::TimedOut { .. }))),
            "{cloned:?}"
        );
        assert!(!partial.exists(), "no partial checkout");
        drop(silent);
    }
}
