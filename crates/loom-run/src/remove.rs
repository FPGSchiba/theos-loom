//! Removes a directory tree that a run may have left with directories Loom cannot enter.
//!
//! An agent can leave directories without write or search permission in its worktree (`0o555`,
//! `0o000`); they belong to Loom's user (keep-id), but `remove_dir_all` cannot empty them. On
//! `PermissionDenied`, [`remove_tree`] grants the owner `rwx` on every directory of the tree and
//! tries once more. Custom code: `std::fs::remove_dir_all` and the `remove_dir_all` crate (by
//! its own docs) make no chmod changes on Unix.

use std::io;
use std::path::Path;

/// Removes the directory `path` with all it holds, directories without write or search
/// permission included (Unix). Symlinks are removed, never followed.
///
/// Call it only when no process still writes into the tree (a run's session has stopped):
/// granting permissions checks each directory, then changes it.
///
/// # Errors
/// The operating system's error when the tree cannot be removed.
pub(crate) async fn remove_tree(path: &Path) -> io::Result<()> {
    let owned = path.to_owned();
    tokio::task::spawn_blocking(move || remove_blocking(&owned))
        .await
        .map_err(io::Error::other)?
}

/// Like [`remove_tree`], but never changes a permission: for a tree a process may still write
/// into (its session did not stop), where granting permissions could be raced. A tree with
/// directories Loom cannot enter stays, and the error says so.
///
/// # Errors
/// The operating system's error when the tree cannot be removed.
pub(crate) async fn remove_tree_plain(path: &Path) -> io::Result<()> {
    let owned = path.to_owned();
    tokio::task::spawn_blocking(move || std::fs::remove_dir_all(owned))
        .await
        .map_err(io::Error::other)?
}

fn remove_blocking(path: &Path) -> io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            open_up(path);
            std::fs::remove_dir_all(path)
        }
        other => other,
    }
}

/// Grants the owner `rwx` on `dir` and every directory below it, without following symlinks.
/// Best effort: what cannot be opened up makes the second removal fail with its own error.
#[cfg(unix)]
fn open_up(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::symlink_metadata(dir) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    let mode = meta.permissions().mode();
    if mode & 0o700 != 0o700 {
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(mode | 0o700));
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            // Checked again by `open_up` itself; a directory swapped for a symlink since
            // `read_dir` is not descended into.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                open_up(&entry.path());
            }
        }
    }
}

/// Windows: no directory permissions to open up; the second removal fails like the first.
#[cfg(not(unix))]
fn open_up(_dir: &Path) {}

#[cfg(all(test, unix))]
mod tests {
    use std::fs::{self, Permissions};
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[tokio::test]
    async fn the_plain_removal_leaves_a_closed_directory_alone_and_reports_it() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("run");
        let closed = root.join("closed");
        fs::create_dir_all(closed.join("inner")).expect("dir");
        fs::set_permissions(&closed, Permissions::from_mode(0o000)).expect("chmod");

        let removed = remove_tree_plain(&root).await;
        let mode = fs::metadata(&closed).expect("meta").permissions().mode() & 0o777;
        // Let the tempdir clean up.
        fs::set_permissions(&closed, Permissions::from_mode(0o700)).expect("chmod");

        assert!(removed.is_err(), "a closed directory is not removed");
        assert_eq!(mode, 0o000, "no permission was granted");
    }

    #[tokio::test]
    async fn open_up_does_not_follow_a_symlink_to_a_closed_directory() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let outside = tmp.path().join("outside");
        fs::create_dir(&outside).expect("dir");
        fs::set_permissions(&outside, Permissions::from_mode(0o000)).expect("chmod");
        let root = tmp.path().join("run");
        fs::create_dir(&root).expect("dir");
        std::os::unix::fs::symlink(&outside, root.join("link")).expect("symlink");

        open_up(&root);
        let mode = fs::metadata(&outside).expect("meta").permissions().mode() & 0o777;
        fs::set_permissions(&outside, Permissions::from_mode(0o700)).expect("chmod");

        assert_eq!(mode, 0o000, "the symlink's target was left alone");
    }

    #[tokio::test]
    async fn a_tree_with_directories_without_write_or_search_permission_is_removed() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("run");
        let read_only = root.join("work").join("read-only");
        let closed = root.join("work").join("closed");
        for dir in [&read_only, &closed.join("inner")] {
            fs::create_dir_all(dir).expect("dir");
        }
        fs::write(read_only.join("file"), "x").expect("file");
        fs::write(closed.join("inner").join("file"), "x").expect("file");
        fs::set_permissions(&read_only, Permissions::from_mode(0o555)).expect("chmod");
        fs::set_permissions(&closed, Permissions::from_mode(0o000)).expect("chmod");

        let removed = remove_tree(&root).await;

        assert!(removed.is_ok(), "{removed:?}");
        assert!(!root.exists(), "the tree is gone");
    }
}
