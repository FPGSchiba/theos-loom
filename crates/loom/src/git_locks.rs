//! Removing the lock files a killed git leaves in a repository Loom keeps for itself (the clones of
//! the state sync and the planning poller, the inspection repositories at a start): with one of them every later git command there fails, and nobody but
//! Loom would remove it.

use std::path::{Path, PathBuf};

/// Removes every `*.lock` file under `<clone>/.git`, except below `objects/` (it never holds
/// one and is large). Returns the files removed; each is logged. A clone that is not there has none.
///
/// Only call this when no git command runs in the clone: it is Loom's own and has one user, so
/// every lock found is a leftover of a git command that was killed. That holds because every git
/// command there runs with `gc.autoDetach=false` and `maintenance.autoDetach=false`: no detached gc
/// holds a lock once a call has run to its end. A cancelled call or a killed Loom can orphan an
/// attached auto-gc (only the direct git child is killed). Ruled: rare, the harm stays inside
/// Loom's own clone, and the next fetch plus `reset --hard` repairs it.
///
/// # Errors
/// The first I/O error other than a missing file or directory.
pub(crate) async fn remove_stale_locks(clone: &Path) -> std::io::Result<Vec<PathBuf>> {
    remove_stale_locks_in(&clone.join(".git")).await
}

/// [`remove_stale_locks`] for the git directory `git` itself, such as a bare repository.
///
/// # Errors
/// As [`remove_stale_locks`].
pub(crate) async fn remove_stale_locks_in(git: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut removed = Vec::new();
    let mut dirs = vec![git.to_owned()];
    while let Some(dir) = dirs.pop() {
        let mut entries = match tokio::fs::read_dir(&dir).await {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "lock") {
                // A lock that is not a file (a directory) can't be removed here: that is an error.
                match tokio::fs::remove_file(&path).await {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(e) => return Err(e),
                }
                tracing::warn!(lock = %path.display(), "removed a stale git lock");
                removed.push(path);
            } else if entry.file_type().await?.is_dir()
                && !(dir == git && entry.file_name() == "objects")
            {
                dirs.push(path);
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-02.3
    #[tokio::test]
    async fn removes_locks_but_not_below_objects() -> Result<(), Box<dyn std::error::Error>> {
        let tmp = tempfile::tempdir()?;
        let git = tmp.path().join(".git");
        for dir in ["refs/heads", "refs/remotes/origin", "objects/pack"] {
            std::fs::create_dir_all(git.join(dir))?;
        }
        let stale = [
            "index.lock",
            "HEAD.lock",
            "refs/heads/main.lock",
            "refs/remotes/origin/main.lock",
        ];
        for file in stale
            .iter()
            .chain(&["objects/pack/x.lock", "HEAD", "refs/heads/main"])
        {
            std::fs::write(git.join(file), "")?;
        }
        let removed = remove_stale_locks(tmp.path()).await?;
        assert_eq!(removed.len(), stale.len());
        for file in stale {
            assert!(!git.join(file).exists(), "{file}");
        }
        for file in ["objects/pack/x.lock", "HEAD", "refs/heads/main"] {
            assert!(git.join(file).exists(), "{file}");
        }
        Ok(())
    }
}
