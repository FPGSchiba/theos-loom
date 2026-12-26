//! The workflow kit at its pinned version (spec §5.3 step 3).
//!
//! Each version is cloned once to `<data_dir>/kits/<hash of repository>/<version>`, then its
//! files are made read-only: a run mounts the kit read-only, and nothing edits it on the host.

use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;
use thiserror::Error;

use crate::config::{KitRef, RunConfig};
use crate::git::{self, GitError};
use crate::git_auth::{AuthError, GitAuth};
use crate::ident::short_hash;
use crate::locks;
use crate::remove::remove_tree;
use crate::workspace::{WorkspaceError, entries};

/// What a half-made checkout's name ends with.
const PARTIAL: &str = ".partial";
/// The kit's manifest, relative to its root (spec R-d).
const MANIFEST: &str = ".claude-plugin/plugin.json";
/// What a pinned ref starts with when it names a released kit (spec R-d, R-e).
const TAG_PREFIX: &str = "kit-v";

/// The part of the manifest Loom reads; other fields are the plugin system's.
#[derive(Deserialize)]
struct Manifest {
    version: String,
}

/// The kit could not be prepared.
#[derive(Debug, Error)]
pub enum KitError {
    /// A git command failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// The token variable of the repository is not set; only its name is said.
    #[error("the token variable `{var}` is not set")]
    MissingToken {
        /// The variable's name.
        var: String,
    },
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
    /// The checkout has no readable manifest.
    #[error("the kit has no manifest at {0}")]
    NoManifest(PathBuf),
    /// The manifest is not JSON with a `version`.
    #[error("the kit's manifest {path} is invalid: {source}")]
    BadManifest {
        /// The manifest.
        path: PathBuf,
        /// What the parser said.
        #[source]
        source: serde_json::Error,
    },
    /// The ref `kit-v<tag>` is pinned, but the manifest says another version.
    #[error("the kit is pinned at kit-v{tag}, but its manifest says {manifest}")]
    VersionMismatch {
        /// The version in the ref.
        tag: String,
        /// The version in the manifest.
        manifest: String,
    },
}

impl From<AuthError> for KitError {
    fn from(error: AuthError) -> Self {
        match error {
            AuthError::MissingToken { var } => Self::MissingToken { var },
            AuthError::Git(e) => Self::Git(e),
        }
    }
}

/// A checkout of the kit.
#[derive(Debug, Clone)]
pub struct Kit {
    path: PathBuf,
    manifest_version: String,
}

impl Kit {
    /// Makes sure the checkout of `kit` exists, cloning it once with `--depth 1`.
    ///
    /// # Errors
    /// [`KitError`] for a bad version, a failed git command or a failed file operation.
    pub async fn prepare(
        config: &RunConfig,
        kit: &KitRef,
        auth: &GitAuth,
    ) -> Result<Self, KitError> {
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
            let manifest_version = checked_version(&path, version)?;
            return Ok(Self {
                path,
                manifest_version,
            });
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
        clone_partial(&kit.repository, version, &partial, auth, git::CLONE_LIMIT).await?;
        let manifest_version = match checked_version(&partial, version) {
            Ok(found) => found,
            Err(error) => {
                // Best effort: the error that matters is the manifest's.
                let _ = remove_dir(&partial).await;
                return Err(error);
            }
        };
        make_read_only(&partial).await?;
        tokio::fs::rename(&partial, &path)
            .await
            .map_err(|source| KitError::Io {
                what: "rename",
                path: partial.clone(),
                source,
            })?;
        Ok(Self {
            path,
            manifest_version,
        })
    }

    /// The version the kit's manifest says (spec R-e).
    #[must_use]
    pub fn manifest_version(&self) -> &str {
        &self.manifest_version
    }

    /// The checkout's directory.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Reads the manifest of the checkout at `root`; a ref `kit-v<x>` must match its version.
fn checked_version(root: &Path, pinned: &str) -> Result<String, KitError> {
    let path = root.join(MANIFEST);
    let text = std::fs::read_to_string(&path).map_err(|source| match source.kind() {
        std::io::ErrorKind::NotFound => KitError::NoManifest(path.clone()),
        _ => KitError::Io {
            what: "read",
            path: path.clone(),
            source,
        },
    })?;
    let manifest: Manifest =
        serde_json::from_str(&text).map_err(|source| KitError::BadManifest { path, source })?;
    match pinned.strip_prefix(TAG_PREFIX) {
        Some(tag) if tag != manifest.version => Err(KitError::VersionMismatch {
            tag: tag.to_owned(),
            manifest: manifest.version,
        }),
        _ => Ok(manifest.version),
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
/// limits and `limit` ([`GitAuth::network`]); on any failure the partial checkout is removed.
async fn clone_partial(
    repository: &str,
    version: &str,
    partial: &Path,
    auth: &GitAuth,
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
    if let Err(error) = auth.network(None, &args, limit).await {
        // Best effort: the error that matters is the clone's.
        let _ = remove_dir(partial).await;
        return Err(error.into());
    }
    Ok(())
}

async fn remove_dir(path: &Path) -> Result<(), KitError> {
    remove_tree(path).await.map_err(|source| KitError::Io {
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

    /// A local kit repository whose manifest says `manifest` (none when `None`), tagged `tag`
    /// and with the branch `loom-kit-1.0.0`.
    fn kit_repo(dir: &Path, manifest: Option<&str>, tag: &str) {
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
                .args(["-c", "commit.gpgsign=false"])
                .args(args)
                .output()
                .expect("git runs");
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        std::fs::create_dir_all(dir.join(".claude-plugin")).expect("dir");
        std::fs::write(dir.join("README"), "kit").expect("file");
        if let Some(version) = manifest {
            std::fs::write(
                dir.join(".claude-plugin/plugin.json"),
                format!(r#"{{"name":"loom-kit","version":"{version}","other":[1]}}"#),
            )
            .expect("manifest");
        }
        git(&["init", "-q", "-b", "main"]);
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "kit"]);
        git(&["tag", tag]);
        git(&["branch", "loom-kit-1.0.0"]);
    }

    async fn prepare(manifest: Option<&str>, tag: &str, pinned: &str) -> Result<Kit, KitError> {
        let tmp = tempfile::tempdir().expect("tempdir");
        let source = tmp.path().join("kit");
        kit_repo(&source, manifest, tag);
        let config = RunConfig::from_toml(&format!(
            "data_dir = '{}'\nimage = 'i'\nproxy_image = 'p'\n",
            tmp.path().join("data").display()
        ))
        .expect("config");
        let kit = KitRef {
            repository: source.display().to_string(),
            version: pinned.to_owned(),
        };
        let result = Kit::prepare(&config, &kit, &GitAuth::ambient()).await;
        if let Ok(kit) = &result {
            // The checkout is read-only; make it deletable for the temp dir.
            let _ = crate::remove::remove_tree(kit.path()).await;
        }
        result
    }

    // AC: TU-04.5
    #[tokio::test]
    async fn a_matching_kit_tag_is_accepted_and_its_version_read() {
        let kit = prepare(Some("1.0.0"), "kit-v1.0.0", "kit-v1.0.0").await;
        assert_eq!(kit.expect("prepared").manifest_version(), "1.0.0");
    }

    // AC: TU-04.5
    #[tokio::test]
    async fn a_kit_tag_that_disagrees_with_the_manifest_is_refused() {
        let error = prepare(Some("1.0.0"), "kit-v1.0.1", "kit-v1.0.1").await;
        assert!(
            matches!(&error, Err(KitError::VersionMismatch { tag, manifest })
                if tag == "1.0.1" && manifest == "1.0.0"),
            "{error:?}"
        );
    }

    // AC: TU-04.5
    #[tokio::test]
    async fn a_branch_ref_is_accepted_whatever_the_manifest_says() {
        let kit = prepare(Some("1.0.0"), "kit-v1.0.0", "loom-kit-1.0.0").await;
        assert_eq!(kit.expect("prepared").manifest_version(), "1.0.0");
    }

    // AC: TU-04.5
    #[tokio::test]
    async fn a_kit_without_a_manifest_is_refused() {
        let error = prepare(None, "kit-v1.0.0", "kit-v1.0.0").await;
        assert!(matches!(error, Err(KitError::NoManifest(_))), "{error:?}");
    }

    #[tokio::test]
    async fn a_stalled_kit_clone_times_out_and_leaves_no_partial() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = silent.local_addr().expect("addr").port();
        let url = format!("http://127.0.0.1:{port}/kit.git");
        let partial = tmp.path().join("v1.partial");

        let cloned = tokio::time::timeout(
            Duration::from_secs(30),
            clone_partial(
                &url,
                "v1",
                &partial,
                &GitAuth::ambient(),
                Duration::from_secs(2),
            ),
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
