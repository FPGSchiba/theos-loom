//! Keeping a mirror up to date without ever losing it (spec P05 §11.8).
//!
//! A failed fetch never removes the mirror. A new one is cloned beside it (`<mirror>.partial`) and
//! swapped in only when the clone is complete, under the mirror's lock (the caller's). The swap is
//! two renames: the old mirror to `<mirror>.dead-*`, the new one into place. Between the two the
//! mirror's path holds nothing, and if Loom is killed there, the next refresh and the next start
//! ([`restore_all`]) put the old mirror back before anything else; only then is a `.dead-*` a
//! leftover that may go.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::git_auth::GitAuth;
use crate::remove::remove_tree;
use crate::workspace::{WorkspaceError, entries};

/// What a set-aside mirror's name gets, before a unique suffix.
pub(crate) const DEAD: &str = ".dead-";
/// What a mirror that is still being cloned gets added to its name.
pub(crate) const PARTIAL: &str = ".partial";

/// Makes the names of set-aside mirrors unique within this process.
static SWAPS: AtomicU64 = AtomicU64::new(0);

/// Every object a mirror takes from its remote is checked (spec P05 §10.10 H4), on the fetch and
/// on the first clone. The clone is `--no-local`, so a remote that is a local path goes through
/// the same transport and the same check.
const FSCK: &str = "fetch.fsckObjects=true";

/// Brings `mirror` up to date with `url`, or makes it: a fetch when it exists, else a first
/// clone. When the fetch fails for any reason (it timed out, or a git killed earlier left
/// `*.lock` files that make every later fetch fail), a new mirror is cloned beside the old one
/// and swapped in once complete; when that clone fails too, the old mirror stays as it was and
/// the clone's error is returned. The caller holds the mirror's lock.
pub(crate) async fn refresh_mirror(
    mirror: &Path,
    url: &OsStr,
    auth: &GitAuth,
    fetch_limit: Duration,
    clone_limit: Duration,
) -> Result<(), WorkspaceError> {
    restore(mirror).await?;
    if mirror.exists() {
        match fetch_mirror(mirror, auth, fetch_limit).await {
            Ok(()) => return Ok(()),
            // The mirror is fine; a clone would lack the token too.
            Err(error @ WorkspaceError::MissingToken { .. }) => return Err(error),
            Err(error) => {
                tracing::warn!(%error, mirror = %mirror.display(), "the fetch failed; cloning a new mirror beside it");
            }
        }
    }
    create_mirror(mirror, url, auth, clone_limit).await
}

/// Fetches `mirror`, bounded by git's low-speed limits and `limit` ([`GitAuth::network`]).
async fn fetch_mirror(
    mirror: &Path,
    auth: &GitAuth,
    limit: Duration,
) -> Result<(), WorkspaceError> {
    // Run outside the mirror (`--git-dir`), so no process of the fetch has it as its working
    // directory and it can be renamed even while a killed fetch's helper still winds down.
    let args = [
        "--git-dir".as_ref(),
        mirror.as_os_str(),
        "-c".as_ref(),
        FSCK.as_ref(),
        "fetch".as_ref(),
        "--prune".as_ref(),
        "--quiet".as_ref(),
    ];
    auth.network(None, &args, limit).await?;
    Ok(())
}

/// Clones the mirror beside its final path and swaps it in, so a cancelled, crashed or timed-out
/// clone never leaves a half mirror that later runs would take for a good one, and never takes
/// a good one away. The clone is bounded by git's low-speed limits and `limit`
/// ([`GitAuth::network`]).
pub(crate) async fn create_mirror(
    mirror: &Path,
    url: &OsStr,
    auth: &GitAuth,
    limit: Duration,
) -> Result<(), WorkspaceError> {
    let partial = sibling(mirror, PARTIAL);
    if partial.exists() {
        remove_dir(&partial).await?;
    }
    let args = [
        "clone".as_ref(),
        "--mirror".as_ref(),
        // `clone -c` sets it in the mirror's own config, before the first fetch.
        "-c".as_ref(),
        FSCK.as_ref(),
        "--no-local".as_ref(),
        "--quiet".as_ref(),
        "--".as_ref(),
        url,
        partial.as_os_str(),
    ];
    if let Err(error) = auth.network(None, &args, limit).await {
        // Best effort: the error that matters is the clone's. A partial left here is removed
        // by the next clone.
        let _ = remove_dir(&partial).await;
        return Err(error.into());
    }
    swap_in(mirror, &partial)?;
    remove_dead(mirror).await;
    Ok(())
}

/// Renames `from` to `to`.
fn rename(from: &Path, to: &Path) -> Result<(), WorkspaceError> {
    std::fs::rename(from, to).map_err(|source| WorkspaceError::Io {
        what: "rename",
        path: from.to_owned(),
        source,
    })
}

/// Puts the complete `partial` in the place of `mirror`: the old one is renamed to a unique
/// `<mirror>.dead-<…>` sibling first, so it is never missing for longer than between two renames
/// ([`restore`] covers a kill there), and removed once the new one is in place, best effort. A
/// dead sibling that stays is harmless: nothing reads it, and the next swap tries again.
///
/// Blocking calls, no `.await` between the two renames: a cancelled task can never be dropped
/// while the mirror's path holds nothing.
fn swap_in(mirror: &Path, partial: &Path) -> Result<(), WorkspaceError> {
    if !mirror.exists() {
        return rename(partial, mirror);
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let dead = sibling(
        mirror,
        &format!(
            "{DEAD}{}-{nanos}-{}",
            std::process::id(),
            SWAPS.fetch_add(1, Ordering::Relaxed)
        ),
    );
    rename(mirror, &dead)?;
    if let Err(error) = rename(partial, mirror) {
        // The old mirror goes back; the complete clone is of no use without its place.
        if let Err(back) = rename(&dead, mirror) {
            tracing::error!(%back, mirror = %mirror.display(), "could not put the old mirror back");
        }
        return Err(error);
    }
    Ok(())
}

/// Puts the set-aside mirror back when `mirror` is missing and one is there: Loom was killed
/// between the two renames of a swap. The newest swap, by the time in the name, is the one (an
/// older one can only be a leftover of an earlier swap whose removal failed, and then `mirror` was
/// not missing).
pub(crate) async fn restore(mirror: &Path) -> Result<(), WorkspaceError> {
    if mirror.exists() {
        return Ok(());
    }
    let newest = dead_siblings(mirror)
        .await?
        .into_iter()
        .max_by_key(|dead| swapped_at(dead));
    let Some(dead) = newest else {
        return Ok(());
    };
    tracing::warn!(mirror = %mirror.display(), "a swap of the mirror was interrupted; putting the old one back");
    rename(&dead, mirror)
}

/// The time (nanoseconds since the epoch) a set-aside mirror's name says it was set aside at; 0
/// when the name has none.
fn swapped_at(dead: &Path) -> u128 {
    let name = dead.file_name().map(|n| n.to_string_lossy().into_owned());
    name.as_deref()
        .and_then(|name| name.rsplit_once(DEAD))
        .and_then(|(_, tail)| tail.split('-').nth(1))
        .and_then(|nanos| nanos.parse().ok())
        .unwrap_or(0)
}

/// [`restore`] for every mirror under `dir` that has a set-aside one: the start of the service
/// runs it before it removes leftovers. One mirror that cannot be restored does not stop the
/// others; the first error is returned.
pub(crate) async fn restore_all(dir: &Path) -> Result<(), WorkspaceError> {
    let mut first = None;
    for dead in entries(dir, |name| name.contains(DEAD)).await? {
        let name = dead
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if let Some((own, _)) = name.split_once(DEAD)
            && let Err(error) = restore(&dir.join(own)).await
        {
            tracing::warn!(%error, "could not restore a mirror");
            first.get_or_insert(error);
        }
    }
    first.map_or(Ok(()), Err)
}

/// Whether `leftover` is a set-aside mirror with nothing in its mirror's place: the only copy
/// there is, which no sweep may remove.
pub(crate) fn is_only_copy(leftover: &Path) -> bool {
    let name = leftover
        .file_name()
        .map(|n| n.to_string_lossy().into_owned());
    let Some((own, _)) = name.as_deref().and_then(|name| name.split_once(DEAD)) else {
        return false;
    };
    !leftover.with_file_name(own).exists()
}

/// The set-aside mirrors of `mirror`.
async fn dead_siblings(mirror: &Path) -> Result<Vec<PathBuf>, WorkspaceError> {
    let (Some(parent), Some(own)) = (mirror.parent(), mirror.file_name()) else {
        return Ok(Vec::new());
    };
    let mut prefix = own.to_owned();
    prefix.push(DEAD);
    let prefix = prefix.to_string_lossy().into_owned();
    entries(parent, |name| name.starts_with(&prefix)).await
}

/// Removes the dead siblings of `mirror`, best effort.
async fn remove_dead(mirror: &Path) {
    let dead_ones = dead_siblings(mirror).await.unwrap_or_else(|error| {
        tracing::warn!(%error, "could not list the dropped mirrors");
        Vec::new()
    });
    for dead in dead_ones {
        if let Err(cleanup) = remove_dir(&dead).await {
            tracing::warn!(%cleanup, "could not remove a dropped mirror");
        }
    }
}

/// `path` with `suffix` added to its name.
fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

async fn remove_dir(path: &Path) -> Result<(), WorkspaceError> {
    remove_tree(path)
        .await
        .map_err(|source| WorkspaceError::Io {
            what: "remove",
            path: path.to_owned(),
            source,
        })
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;
    use crate::config::RunConfig;
    use crate::git::{self, GitError};
    use crate::workspace::Workspace;

    fn git_in(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .expect("git runs");
        assert!(status.success(), "git {args:?}");
    }

    /// A repository with one commit, and a mirror of it at `<tmp>/mirror.git`.
    async fn repo_and_mirror(tmp: &Path) -> (PathBuf, PathBuf) {
        let repo = tmp.join("repo");
        std::fs::create_dir_all(&repo).expect("repo dir");
        git_in(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "a").expect("write");
        git_in(&repo, &["add", "."]);
        git_in(
            &repo,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "a",
            ],
        );
        let mirror = tmp.join("mirror.git");
        create_mirror(
            &mirror,
            repo.as_os_str(),
            &GitAuth::ambient(),
            git::CLONE_LIMIT,
        )
        .await
        .expect("mirror");
        (repo, mirror)
    }

    /// Whether git can read the mirror's `HEAD`.
    fn readable(mirror: &Path) -> bool {
        Command::new("git")
            .arg("--git-dir")
            .arg(mirror)
            .args(["rev-parse", "HEAD"])
            .output()
            .expect("git runs")
            .status
            .success()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(dir)
            .expect("read")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    // A failed fetch never removes the mirror (spec P05 §11.8).
    // AC: TU-03.1
    #[tokio::test]
    async fn a_stalled_fetch_times_out_and_keeps_the_mirror() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (_repo, mirror) = repo_and_mirror(tmp.path()).await;
        // A server that accepts the connection and never answers.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = silent.local_addr().expect("addr").port();
        let url = format!("http://127.0.0.1:{port}/r.git");
        git_in(&mirror, &["remote", "set-url", "origin", &url]);
        git_in(&mirror, &["config", "remote.origin.proxy", ""]);

        let limit = Duration::from_secs(2);

        let fetched = tokio::time::timeout(
            Duration::from_secs(30),
            refresh_mirror(&mirror, OsStr::new(&url), &GitAuth::ambient(), limit, limit),
        )
        .await
        .expect("the fetch and the fresh clone end within their limits");

        assert!(
            matches!(fetched, Err(WorkspaceError::Git(GitError::TimedOut { .. }))),
            "{fetched:?}"
        );
        assert_eq!(
            names(tmp.path()),
            ["mirror.git", "repo"],
            "nothing is left over"
        );
        assert!(readable(&mirror), "the old mirror is still there");
        drop(silent);
    }

    // AC: TU-05.4
    #[tokio::test]
    async fn a_fetch_that_fails_while_the_remote_is_away_leaves_the_mirror_readable() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (repo, mirror) = repo_and_mirror(tmp.path()).await;
        let away = tmp.path().join("repo-moved");
        std::fs::rename(&repo, &away).expect("the remote goes away");

        let refreshed = refresh_mirror(
            &mirror,
            repo.as_os_str(),
            &GitAuth::ambient(),
            git::FETCH_LIMIT,
            git::CLONE_LIMIT,
        )
        .await;

        assert!(
            matches!(refreshed, Err(WorkspaceError::Git(_))),
            "{refreshed:?}"
        );
        assert!(readable(&mirror));
        assert_eq!(names(tmp.path()), ["mirror.git", "repo-moved"]);
    }

    // AC: TU-05.4
    #[tokio::test]
    async fn a_fetch_that_fails_for_a_stale_lock_swaps_in_a_complete_new_mirror() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (repo, mirror) = repo_and_mirror(tmp.path()).await;
        // What a killed git leaves: every later fetch fails on it. And a half clone of an earlier
        // try, which the new clone replaces.
        std::fs::write(repo.join("b.txt"), "b").expect("write");
        git_in(&repo, &["add", "."]);
        git_in(
            &repo,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "b",
            ],
        );
        std::fs::write(mirror.join("refs/heads/main.lock"), "").expect("stale lock");
        let partial = tmp.path().join("mirror.git.partial");
        std::fs::create_dir_all(partial.join("objects")).expect("partial");

        refresh_mirror(
            &mirror,
            repo.as_os_str(),
            &GitAuth::ambient(),
            git::FETCH_LIMIT,
            git::CLONE_LIMIT,
        )
        .await
        .expect("a new mirror replaces the old");

        assert!(readable(&mirror));
        assert!(
            !mirror.join("refs/heads/main.lock").exists(),
            "it is a new one"
        );
        let head = |git_dir: &Path| {
            let out = Command::new("git")
                .arg("--git-dir")
                .arg(git_dir)
                .args(["rev-parse", "HEAD"])
                .output()
                .expect("git runs");
            String::from_utf8(out.stdout).expect("utf-8")
        };
        assert_eq!(
            head(&mirror),
            head(&repo.join(".git")),
            "it has the new commit"
        );
        assert_eq!(names(tmp.path()), ["mirror.git", "repo"]);
    }

    // Loom killed between the two renames: the old mirror must still be there for the next start.
    // AC: TU-05.4
    #[tokio::test]
    async fn a_mirror_left_between_its_two_renames_is_restored_by_the_next_start() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (_repo, mirror) = repo_and_mirror(tmp.path()).await;
        let config = config_in(tmp.path());
        let mirrors = config.data_dir.join("mirrors");
        std::fs::create_dir_all(&mirrors).expect("mirrors dir");
        let live = mirrors.join("m.git");
        std::fs::rename(&mirror, &live).expect("move");
        std::fs::rename(&live, mirrors.join("m.git.dead-1-2-3")).expect("set aside");
        std::fs::create_dir_all(mirrors.join("m.git.partial/objects")).expect("partial");

        Workspace::sweep(&config, &std::collections::HashSet::new())
            .await
            .expect("sweep");

        assert!(readable(&live), "the old mirror is back");
        assert_eq!(names(&mirrors), ["m.git"]);
    }

    // The same, found by a refresh that runs without a sweep before it.
    // AC: TU-05.4
    #[tokio::test]
    async fn a_refresh_restores_a_mirror_left_between_its_two_renames() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (repo, mirror) = repo_and_mirror(tmp.path()).await;
        std::fs::rename(&mirror, tmp.path().join("mirror.git.dead-1-2-3")).expect("set aside");

        // The remote is away too: the old mirror is all there is.
        let away = tmp.path().join("repo-moved");
        std::fs::rename(&repo, &away).expect("the remote goes away");
        let refreshed = refresh_mirror(
            &mirror,
            repo.as_os_str(),
            &GitAuth::ambient(),
            git::FETCH_LIMIT,
            git::CLONE_LIMIT,
        )
        .await;

        assert!(refreshed.is_err());
        assert!(readable(&mirror), "the old mirror was put back first");
    }

    fn config_in(dir: &Path) -> RunConfig {
        RunConfig::from_toml(&format!(
            "data_dir = '{}'
image = 'i'
proxy_image = 'p'
",
            dir.join("data").display()
        ))
        .expect("config")
    }

    // AC: TU-03.1
    #[tokio::test]
    async fn a_stalled_first_clone_times_out_and_leaves_no_mirror() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let silent = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = silent.local_addr().expect("addr").port();
        let url = format!("http://127.0.0.1:{port}/r.git");
        let mirror = tmp.path().join("mirror.git");

        let created = tokio::time::timeout(
            Duration::from_secs(30),
            create_mirror(
                &mirror,
                OsStr::new(&url),
                &GitAuth::ambient(),
                Duration::from_secs(2),
            ),
        )
        .await
        .expect("the clone ends within its limit");

        assert!(
            matches!(created, Err(WorkspaceError::Git(GitError::TimedOut { .. }))),
            "{created:?}"
        );
        assert!(!mirror.exists(), "no mirror");
        assert!(
            !tmp.path().join("mirror.git.partial").exists(),
            "no partial mirror"
        );
        drop(silent);
    }

    // The newest swap is the one to restore, by the time in the name, not by the folder's mtime.
    // AC: TU-05.4
    #[tokio::test]
    async fn the_set_aside_mirror_that_is_newest_by_its_name_is_restored() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let mirror = tmp.path().join("m.git");
        // The newer swap's folder is made first, so the older one has the later mtime.
        for name in ["m.git.dead-1-200-0", "m.git.dead-1-100-0"] {
            std::fs::create_dir_all(tmp.path().join(name)).expect("dead");
            std::fs::write(tmp.path().join(name).join("which"), name).expect("marker");
            std::thread::sleep(Duration::from_millis(20));
        }

        restore(&mirror).await.expect("restore");

        let which = std::fs::read_to_string(mirror.join("which")).expect("marker");
        assert_eq!(which, "m.git.dead-1-200-0");
    }

    // The second rename failing puts the old mirror back.
    // AC: TU-05.4
    #[tokio::test]
    async fn a_swap_whose_second_rename_fails_leaves_the_old_mirror_in_place() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (_repo, mirror) = repo_and_mirror(tmp.path()).await;
        let missing_partial = tmp.path().join("mirror.git.partial");

        let swapped = swap_in(&mirror, &missing_partial);

        assert!(
            matches!(swapped, Err(WorkspaceError::Io { .. })),
            "{swapped:?}"
        );
        assert!(readable(&mirror), "the old mirror is back at its path");
        assert_eq!(names(tmp.path()), ["mirror.git", "repo"]);
    }
}
