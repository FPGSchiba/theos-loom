//! A clone Loom keeps of its own (the planning poller's, the state sync's mirror) is whole, or it
//! is not there.
//!
//! A `git clone` killed half-way (SIGKILL, a power cut) leaves a folder with a `.git` that does
//! not open; taken as a clone, every later fetch fails, or works on a broken tree. So a clone is
//! made in a sibling `<name>.partial` folder, configured there, and renamed into place only when
//! it is complete; a folder in place that git cannot open as a work tree with a `HEAD` is removed
//! and cloned again. Everything goes through the git CLI (T5).

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use loom_run::git::{CLONE_LIMIT, GitError, run};

use crate::git_auth::{AuthError, GitAuth};

/// What to clone, and how.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CloneSpec<'a> {
    /// The remote's URL.
    pub remote: &'a str,
    /// The branch to check out.
    pub branch: &'a str,
    /// Where the clone lives.
    pub clone: &'a Path,
    /// Options for every git command before its subcommand (`-c key=value` pairs).
    pub options: &'a [&'a str],
    /// `git config` values set in the clone before it is put in place.
    pub config: &'a [(&'a str, &'a str)],
}

/// Makes sure `spec.clone` is a whole clone: keeps one that opens, else clones the remote into a
/// partial folder and renames it into place. Returns whether it cloned.
///
/// # Errors
/// When a folder cannot be removed or renamed, or git fails.
pub(crate) async fn ensure<E>(auth: &GitAuth, spec: &CloneSpec<'_>) -> Result<bool, E>
where
    E: From<io::Error> + From<AuthError> + From<GitError>,
{
    let clone = spec.clone;
    if clone.exists() {
        if opens(clone, spec.options).await {
            return Ok(false);
        }
        tracing::warn!(clone = %clone.display(), "the clone does not open; it is cloned again");
        remove(clone)?;
    }
    if let Some(parent) = clone.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let partial = partial_of(clone);
    if partial.exists() {
        remove(&partial)?;
    }
    let mut args: Vec<&OsStr> = spec.options.iter().map(OsStr::new).collect();
    let words = ["clone", "--branch", spec.branch, "--", spec.remote];
    args.extend(words.iter().map(OsStr::new));
    args.push(partial.as_os_str());
    auth.network(None, &args, CLONE_LIMIT).await?;
    for (key, value) in spec.config {
        run(
            Some(&partial),
            &[OsStr::new("config"), OsStr::new(key), OsStr::new(value)],
        )
        .await?;
    }
    tokio::fs::rename(&partial, clone).await?;
    Ok(true)
}

/// The sibling folder a clone is made in.
fn partial_of(clone: &Path) -> PathBuf {
    let mut name = clone.file_name().unwrap_or_default().to_os_string();
    name.push(".partial");
    clone.with_file_name(name)
}

/// Whether git opens `clone` as the top of a work tree with a commit checked out.
async fn opens(clone: &Path, options: &[&str]) -> bool {
    let mut args: Vec<&OsStr> = options.iter().map(OsStr::new).collect();
    args.extend(
        ["rev-parse", "--show-toplevel", "--verify", "HEAD"]
            .iter()
            .map(OsStr::new),
    );
    let Ok(out) = run(Some(clone), &args).await else {
        return false;
    };
    // `--show-toplevel` names the work tree that holds `clone`: a folder inside another clone (the
    // data directory in a repository) is no clone of its own.
    let top = out.lines().next().map(PathBuf::from);
    match (top.map(std::fs::canonicalize), std::fs::canonicalize(clone)) {
        (Some(Ok(top)), Ok(clone)) => top == clone,
        _ => false,
    }
}

fn remove(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    /// Any error of [`ensure`], as its message.
    #[derive(Debug)]
    struct TestError(String);

    impl From<io::Error> for TestError {
        fn from(e: io::Error) -> Self {
            Self(e.to_string())
        }
    }
    impl From<AuthError> for TestError {
        fn from(e: AuthError) -> Self {
            Self(e.to_string())
        }
    }
    impl From<GitError> for TestError {
        fn from(e: GitError) -> Self {
            Self(e.to_string())
        }
    }

    fn git(cwd: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(cwd)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
            .args(args)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    /// A remote with one commit on `main`, and the path of a clone of it.
    fn remote() -> (tempfile::TempDir, String, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir(&work).unwrap();
        git(&work, &["init", "-q", "-b", "main"]);
        std::fs::write(work.join("a"), "a").unwrap();
        git(&work, &["add", "a"]);
        git(&work, &["commit", "-q", "-m", "a"]);
        let url = work.display().to_string();
        let clone = dir.path().join("data/clone");
        (dir, url, clone)
    }

    async fn ensure_at(url: &str, clone: &Path) -> Result<bool, TestError> {
        let spec = CloneSpec {
            remote: url,
            branch: "main",
            clone,
            options: &["-c", "core.autocrlf=false"],
            config: &[("user.name", "Loom")],
        };
        ensure(&GitAuth::ambient(), &spec).await
    }

    #[tokio::test]
    async fn a_clone_is_made_whole_configured_and_kept() {
        let (_dir, url, clone) = remote();
        assert!(ensure_at(&url, &clone).await.unwrap());
        assert!(clone.join("a").exists());
        assert!(!partial_of(&clone).exists());
        let name = run(
            Some(&clone),
            &[OsStr::new("config"), OsStr::new("user.name")],
        )
        .await
        .unwrap();
        assert_eq!(name, "Loom");
        // A whole clone is kept as it is.
        std::fs::write(clone.join("mark"), "kept").unwrap();
        assert!(!ensure_at(&url, &clone).await.unwrap());
        assert!(clone.join("mark").exists());
    }

    #[tokio::test]
    async fn a_half_made_clone_is_removed_and_cloned_again() {
        let (_dir, url, clone) = remote();
        // What a clone killed half-way leaves: a `.git` that does not open, and a partial folder.
        std::fs::create_dir_all(clone.join(".git")).unwrap();
        std::fs::write(clone.join(".git/HEAD"), "garbage").unwrap();
        std::fs::create_dir_all(partial_of(&clone).join(".git")).unwrap();

        assert!(ensure_at(&url, &clone).await.unwrap());

        assert!(clone.join("a").exists());
        assert!(!partial_of(&clone).exists());
        assert!(opens(&clone, &[]).await);
    }

    #[tokio::test]
    async fn a_failed_clone_leaves_nothing_in_place() {
        let (dir, _url, clone) = remote();
        let missing = dir.path().join("no-such-remote").display().to_string();
        let error = ensure_at(&missing, &clone).await.unwrap_err();
        assert!(error.0.contains("no-such-remote"), "{}", error.0);
        assert!(!clone.exists());
    }

    #[tokio::test]
    async fn a_clone_and_a_partial_that_are_files_are_replaced() {
        let (_dir, url, clone) = remote();
        std::fs::create_dir_all(clone.parent().unwrap()).unwrap();
        std::fs::write(&clone, "not a folder").unwrap();
        std::fs::write(partial_of(&clone), "not a folder either").unwrap();

        assert!(ensure_at(&url, &clone).await.unwrap());

        assert!(clone.join("a").exists());
        assert!(!partial_of(&clone).exists());
    }

    #[tokio::test]
    async fn a_parent_that_is_a_file_is_an_io_error() {
        let (dir, url, _clone) = remote();
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, "a file").unwrap();
        let clone = blocker.join("clone");
        let error = ensure_at(&url, &clone).await.unwrap_err();
        // The folder for the clone couldn't be made: nothing was cloned.
        assert!(
            blocker.is_file() && !partial_of(&clone).exists(),
            "{}",
            error.0
        );
    }

    #[tokio::test]
    async fn a_setting_git_refuses_is_a_git_error_and_no_clone_is_left() {
        let (_dir, url, clone) = remote();
        let spec = CloneSpec {
            remote: &url,
            branch: "main",
            clone: &clone,
            options: &[],
            config: &[("nodots", "x")],
        };
        let error = ensure::<TestError>(&GitAuth::ambient(), &spec)
            .await
            .unwrap_err();
        assert!(error.0.contains("config"), "{}", error.0);
        assert!(!clone.exists());
    }
}
