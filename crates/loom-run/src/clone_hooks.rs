//! The git hooks Loom writes into a run's clone (spec R-m).
//!
//! `commit-msg` appends the trailers `Loom-Story` and `Loom-Run` to every commit message with
//! `git interpret-trailers`, so the rule that every commit names its story and run (P06 R8) is
//! enforced in code, not asked of the model.

use std::fs;
use std::io;
use std::path::PathBuf;

use loom_core::run::RunId;

use crate::worker_clone::UnstartedClone;

/// Writes `commit-msg` into the clone's own hooks directory, before its worker starts.
///
/// # Errors
///
/// When git cannot name the hooks directory or the hook cannot be written.
pub async fn install_commit_msg(clone: &UnstartedClone, story: &str, run: RunId) -> io::Result<()> {
    let dir = hooks_dir(clone).await?;
    fs::create_dir_all(&dir)?;
    let path = dir.join("commit-msg");
    fs::write(&path, script(story, run))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// The hooks directory in the git directory of `clone` (the shared one for a linked worktree), which
/// goes with it into the worker's container. Never the one git would use here: a host whose global
/// configuration sets `core.hooksPath` would have a run's hook written into its own folder, for every
/// repository of the host, and the worker would have none.
async fn hooks_dir(clone: &UnstartedClone) -> io::Result<PathBuf> {
    let git_dir = clone
        .git(&["rev-parse", "--git-common-dir"])
        .await
        .map_err(io::Error::other)?;
    Ok(clone.path().join(git_dir).join("hooks"))
}

/// The hook script; every value is single-quoted so a key cannot break out of it.
fn script(story: &str, run: RunId) -> String {
    format!(
        "#!/bin/sh\n\
         # Written by Loom: every commit of this run names its story and its run.\n\
         exec git interpret-trailers --in-place --if-exists addIfDifferent \
         --trailer {} --trailer {} \"$1\"\n",
        quote(&format!("Loom-Story: {story}")),
        quote(&format!("Loom-Run: {run}")),
    )
}

/// `text` as one POSIX shell word.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
        let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into())
        }
    }

    /// A repository, and the same folder as an [`UnstartedClone`].
    fn clone() -> Result<(tempfile::TempDir, UnstartedClone), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        git(dir.path(), &["init", "-q"])?;
        for (key, value) in [
            ("user.email", "t@example.com"),
            ("user.name", "T"),
            ("commit.gpgsign", "false"),
        ] {
            git(dir.path(), &["config", key, value])?;
        }
        let clone = UnstartedClone::new(dir.path().to_owned(), dir.path().to_owned());
        Ok((dir, clone))
    }

    fn commit(dir: &Path, message: &str) -> TestResult {
        git(dir, &["commit", "-q", "--allow-empty", "-m", message])?;
        Ok(())
    }

    fn message(dir: &Path, rev: &str) -> Result<String, Box<dyn std::error::Error>> {
        git(dir, &["log", "-1", "--format=%B", rev])
    }

    // AC: TU-05.2
    #[tokio::test]
    async fn a_commit_gets_both_trailers_once() -> TestResult {
        let (dir, clone) = clone()?;
        let run = RunId::new();
        install_commit_msg(&clone, "ED-12", run).await?;
        commit(dir.path(), "feat: x")?;
        let text = message(dir.path(), "HEAD")?;
        let trailers = format!("Loom-Story: ED-12\nLoom-Run: {run}");
        assert!(text.starts_with("feat: x\n"), "{text}");
        assert!(text.contains(&trailers), "{text}");
        assert_eq!(text.matches("Loom-Story:").count(), 1, "{text}");
        assert_eq!(text.matches("Loom-Run:").count(), 1, "{text}");
        Ok(())
    }

    // AC: TU-05.2
    #[tokio::test]
    async fn trailers_already_present_are_not_added_twice() -> TestResult {
        let (dir, clone) = clone()?;
        let run = RunId::new();
        install_commit_msg(&clone, "ED-12", run).await?;
        let message_with = format!("feat: y\n\nLoom-Story: ED-12\nLoom-Run: {run}\n");
        commit(dir.path(), &message_with)?;
        let text = message(dir.path(), "HEAD")?;
        assert_eq!(text.matches("Loom-Story:").count(), 1, "{text}");
        assert_eq!(text.matches("Loom-Run:").count(), 1, "{text}");
        // A second commit gets its own, once.
        commit(dir.path(), "fix: z")?;
        let text = message(dir.path(), "HEAD")?;
        assert_eq!(text.matches("Loom-Story:").count(), 1, "{text}");
        Ok(())
    }

    // AC: TU-05.2
    #[tokio::test]
    async fn the_hook_goes_where_git_looks_in_a_linked_worktree() -> TestResult {
        let (dir, _) = clone()?;
        commit(dir.path(), "init")?;
        let linked = tempfile::tempdir()?;
        let work = linked.path().join("wt");
        git(
            dir.path(),
            &["worktree", "add", "-q", "-b", "b", &work.to_string_lossy()],
        )?;
        let run = RunId::new();
        let clone = UnstartedClone::new(linked.path().to_owned(), work.clone());
        install_commit_msg(&clone, "ED-13", run).await?;
        commit(&work, "feat: w")?;
        assert!(message(&work, "HEAD")?.contains("Loom-Story: ED-13"));
        Ok(())
    }

    // `core.hooksPath` stands for the host's global configuration here.
    // AC: TU-05.2
    #[tokio::test]
    async fn the_hook_goes_into_the_clone_whatever_hooks_path_the_host_sets() -> TestResult {
        let (dir, clone) = clone()?;
        let host = tempfile::tempdir()?;
        git(
            dir.path(),
            &["config", "core.hooksPath", &host.path().to_string_lossy()],
        )?;
        install_commit_msg(&clone, "ED-12", RunId::new()).await?;
        assert!(dir.path().join(".git/hooks/commit-msg").is_file());
        assert_eq!(fs::read_dir(host.path())?.count(), 0);
        Ok(())
    }

    // AC: TU-05.2
    #[tokio::test]
    async fn a_key_with_a_quote_cannot_break_out_of_the_script() -> TestResult {
        let (dir, clone) = clone()?;
        install_commit_msg(&clone, "a'b; touch pwned", RunId::new()).await?;
        commit(dir.path(), "feat: q")?;
        assert!(message(dir.path(), "HEAD")?.contains("Loom-Story: a'b; touch pwned"));
        assert!(!dir.path().join("pwned").exists());
        Ok(())
    }
}
