//! Removes a directory tree that a run may have left in any shape.
//!
//! An agent can leave directories without write or search permission in its worktree (`0o555`,
//! `0o000`); they belong to Loom's user (keep-id), but nothing in them can be removed. And it can nest
//! directories tens of thousands deep: `std::fs::remove_dir_all` recurses and holds a file
//! descriptor per level, so such a tree would overflow the stack and abort Loom, on every start again.
//!
//! So on Unix the coreutils do it (directive 2): `rm -rf` walks a tree of any depth with bounded
//! memory and descriptors, never follows a link and never changes a permission. When it leaves
//! something, [`remove_tree`] grants the owner `rwx` on the whole tree with `chmod -R`, which does not
//! follow links inside the tree, and tries once more.

use std::io;
use std::path::Path;

/// Removes the directory `path` with all it holds, directories without write or search
/// permission included (Unix). Symlinks are removed, never followed.
///
/// Call it only when no process still writes into the tree (a run's session has stopped):
/// granting permissions checks each directory, then changes it. For a run's directory call
/// [`remove_run_tree`], which asks.
///
/// # Errors
/// The operating system's error when the tree cannot be removed; [`io::ErrorKind::NotFound`] when
/// there is none.
pub async fn remove_tree(path: &Path) -> io::Result<()> {
    blocking(path, |path| {
        let first = remove(path);
        match &first {
            Err(error) if error.kind() != io::ErrorKind::NotFound && open_up(path) => remove(path),
            _ => first,
        }
    })
    .await
}

/// Removes a run's directory. When its session did not stop (`stopped` is false) a worker may still
/// change the tree, so no permission is granted: that could be raced through a directory swapped for
/// a link. A tree with directories Loom cannot enter then stays, the error says so, and the next
/// service start's sweep removes it.
///
/// # Errors
/// As [`remove_tree`].
pub async fn remove_run_tree(path: &Path, stopped: bool) -> io::Result<()> {
    if stopped {
        remove_tree(path).await
    } else {
        blocking(path, remove).await
    }
}

/// Runs `work` on `path` on a blocking thread.
async fn blocking(
    path: &Path,
    work: impl FnOnce(&Path) -> io::Result<()> + Send + 'static,
) -> io::Result<()> {
    let owned = path.to_owned();
    tokio::task::spawn_blocking(move || work(&owned))
        .await
        .map_err(io::Error::other)?
}

/// Removes `path` as it is, without changing a permission.
#[cfg(unix)]
fn remove(path: &Path) -> io::Result<()> {
    // `rm -rf` says nothing of a path that is not there, and takes a file as well.
    if std::fs::symlink_metadata(path)?.is_file() {
        return Err(io::ErrorKind::NotADirectory.into());
    }
    coreutil("rm", &["-rf"], path)
}

/// Windows (tests on a developer's machine): no `rm`; production runs on Linux.
#[cfg(not(unix))]
fn remove(path: &Path) -> io::Result<()> {
    std::fs::remove_dir_all(path)
}

/// Grants the owner `rwx` on everything in the directory `path`; whether there was a directory to
/// open up. Best effort: what cannot be opened up makes the next removal fail with its own error.
#[cfg(unix)]
fn open_up(path: &Path) -> bool {
    // `chmod -R` follows a link it is given by name, though none that it finds.
    let is_dir = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    if is_dir && let Err(error) = coreutil("chmod", &["-R", "u+rwx"], path) {
        tracing::debug!(%error, path = %path.display(), "could not open up all of the tree");
    }
    is_dir
}

/// Windows: no directory permissions to open up.
#[cfg(not(unix))]
fn open_up(_path: &Path) -> bool {
    false
}

/// Runs the coreutils program `name` with `options` on `path`, with nothing of Loom's environment but
/// `PATH`.
#[cfg(unix)]
fn coreutil(name: &str, options: &[&str], path: &Path) -> io::Result<()> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    /// How much of what the program says is kept: it may say a line per file.
    const KEPT: u64 = 2048;
    let mut child = Command::new(name)
        .args(options)
        .arg("--")
        .arg(path)
        .env_clear()
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut said = Vec::new();
    if let Some(mut stderr) = child.stderr.take() {
        (&mut stderr).take(KEPT).read_to_end(&mut said)?;
        io::copy(&mut stderr, &mut io::sink())?;
    }
    let status = child.wait()?;
    if status.success() {
        return Ok(());
    }
    let said = String::from_utf8_lossy(&said);
    Err(io::Error::other(format!(
        "{name} ({status}): {}",
        said.trim()
    )))
}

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

        let removed = remove_run_tree(&root, false).await;
        let mode = fs::metadata(&closed).expect("meta").permissions().mode() & 0o777;
        // Let the tempdir clean up.
        fs::set_permissions(&closed, Permissions::from_mode(0o700)).expect("chmod");

        assert!(removed.is_err(), "a closed directory is not removed");
        assert_eq!(mode, 0o000, "no permission was granted");
    }

    /// Makes `depth` folders in each other under `root`, the last one closed. Each step works from
    /// the folder before it, as the whole path is longer than the system takes.
    fn deep(root: &Path, depth: usize) -> io::Result<()> {
        use rustix::fs::{Mode, OFlags, mkdirat, open, openat};
        let flags = OFlags::DIRECTORY | OFlags::RDONLY;
        fs::create_dir(root)?;
        let mut at = open(root, flags, Mode::empty())?;
        for _ in 1..depth {
            mkdirat(&at, "d", Mode::RWXU)?;
            at = openat(&at, "d", flags, Mode::empty())?;
        }
        mkdirat(&at, "d", Mode::empty())?;
        Ok(())
    }

    // A worker can nest folders deeper than a recursion has stack or file descriptors for: Loom
    // must neither abort over it nor leave it for every later start.
    #[tokio::test]
    async fn a_tree_deeper_than_any_stack_is_removed() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().join("run");
        deep(&root, 30_000).expect("a deep tree");

        let removed = remove_tree(&root).await;

        assert!(removed.is_ok(), "{removed:?}");
        assert!(!root.exists(), "the tree is gone");
    }

    #[tokio::test]
    async fn a_missing_tree_is_not_found_and_a_link_goes_without_its_target() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let missing = remove_tree(&tmp.path().join("nothing")).await;
        assert_eq!(
            missing.err().map(|e| e.kind()),
            Some(io::ErrorKind::NotFound)
        );
        let target = tmp.path().join("target");
        fs::create_dir(&target).expect("dir");
        let link = tmp.path().join("-link");
        std::os::unix::fs::symlink(&target, &link).expect("symlink");
        remove_tree(&link).await.expect("removed");
        assert!(target.is_dir() && fs::symlink_metadata(&link).is_err());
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
