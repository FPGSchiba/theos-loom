//! The per-run clone and the pinned kit (TU-03.1).

mod support;

use std::collections::HashSet;
use std::path::Path;

use loom_core::run::RunId;
use loom_run::WorkerClone;
use loom_run::config::KitRef;
use loom_run::git_auth::GitAuth;
use loom_run::kit::Kit;
use loom_run::workspace::{Workspace, WorkspaceError, run_dir};
use support::{commit_files, config, git, make_repo, plugin_json, spec};

fn kit_ref(repo: &Path, version: &str) -> KitRef {
    KitRef {
        repository: repo.display().to_string(),
        version: version.to_owned(),
    }
}

// AC: TU-03.1
#[tokio::test(flavor = "multi_thread")]
async fn two_runs_of_one_story_get_two_clones() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    git(&repo, &["branch", "story/ED-12"]);
    let config = config(&tmp.path().join("data"));
    let spec = spec(&repo, "story/ED-12", kit_ref(&repo, "v1"));

    let auth = GitAuth::ambient();
    let (one, two) = tokio::join!(
        Workspace::prepare(&config, RunId::new(), &spec, &auth),
        Workspace::prepare(&config, RunId::new(), &spec, &auth)
    );
    let (one, two) = (one.expect("first clone"), two.expect("second clone"));

    assert_ne!(one.path(), two.path());
    for ws in [&one, &two] {
        assert_eq!(git(ws.path(), &["branch", "--show-current"]), "story/ED-12");
    }
    commit_files(one.path(), &[("only-one.txt", "x")], "in one");
    assert!(!two.path().join("only-one.txt").exists());
    assert_ne!(
        git(one.path(), &["rev-parse", "HEAD"]),
        git(two.path(), &["rev-parse", "HEAD"])
    );
}

// AC: TU-03.1
#[tokio::test]
async fn a_clone_shares_no_object_file_with_the_mirror() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    let data = tmp.path().join("data");
    let config = config(&data);
    let spec = spec(&repo, "story/x", kit_ref(&repo, "v1"));

    let ws = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("prepare");

    // A run that rewrites its own object files must leave the mirror's untouched.
    let mirrors = data.join("mirrors");
    let mirror = std::fs::read_dir(&mirrors)
        .expect("mirrors dir")
        .next()
        .expect("one mirror")
        .expect("entry")
        .path();
    let objects = ws.path().join(".git").join("objects");
    let mut checked = 0;
    for entry in walkdir_files(&objects).expect("list objects") {
        let rel = entry.strip_prefix(&objects).expect("under objects");
        let twin = mirror.join("objects").join(rel);
        if !twin.is_file() {
            continue;
        }
        let before = std::fs::read(&twin).expect("read mirror file");
        make_writable(&entry).expect("make writable");
        std::fs::write(&entry, b"tampered").expect("rewrite clone file");
        assert_eq!(std::fs::read(&twin).expect("re-read"), before, "{rel:?}");
        checked += 1;
    }
    assert!(checked > 0, "no object file was compared");
}

fn walkdir_files(dir: &Path) -> std::io::Result<Vec<std::path::PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            files.extend(walkdir_files(&path)?);
        } else {
            files.push(path);
        }
    }
    Ok(files)
}

/// What a prompt-injected run could do: git makes object files read-only, the run's uid undoes it.
#[cfg(unix)]
fn make_writable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn make_writable(path: &Path) -> std::io::Result<()> {
    std::process::Command::new("attrib")
        .arg("-R")
        .arg(path)
        .status()
        .map(|_| ())
}

#[tokio::test]
async fn a_missing_story_branch_starts_from_the_default_branch() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    let config = config(&tmp.path().join("data"));
    let spec = spec(&repo, "story/new", kit_ref(&repo, "v1"));

    let ws = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("prepare");

    assert_eq!(git(ws.path(), &["branch", "--show-current"]), "story/new");
    assert_eq!(
        git(ws.path(), &["rev-parse", "HEAD"]),
        git(&repo, &["rev-parse", "main"])
    );
    assert_eq!(
        git(ws.path(), &["remote", "get-url", "origin"]),
        spec.repo_url
    );
}

#[tokio::test]
async fn an_existing_story_branch_is_checked_out_with_its_commits() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    git(&repo, &["switch", "-q", "-c", "story/ED-12"]);
    commit_files(&repo, &[("story.txt", "s")], "on story");
    git(&repo, &["switch", "-q", "main"]);
    let config = config(&tmp.path().join("data"));
    let spec = spec(&repo, "story/ED-12", kit_ref(&repo, "v1"));

    let ws = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("prepare");

    assert!(ws.path().join("story.txt").exists());
}

#[tokio::test]
async fn a_later_run_sees_what_was_pushed_since() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    let config = config(&tmp.path().join("data"));
    let spec = spec(&repo, "story/new", kit_ref(&repo, "v1"));
    let first = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("first");
    drop(first);

    commit_files(&repo, &[("b.txt", "b")], "later");
    let second = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("second");

    assert!(second.path().join("b.txt").exists());
}

#[tokio::test]
async fn remove_deletes_the_run_dir() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    let config = config(&tmp.path().join("data"));
    let spec = spec(&repo, "story/new", kit_ref(&repo, "v1"));
    let run = RunId::new();
    let ws = Workspace::prepare(&config, run, &spec, &GitAuth::ambient())
        .await
        .expect("prepare");
    let work = ws.path().to_owned();
    let run_dir = tmp.path().join("data").join("runs").join(run.to_string());
    assert!(run_dir.is_dir());

    ws.remove().await.expect("remove");

    assert!(!work.exists());
    assert!(!run_dir.exists());
}

#[tokio::test]
async fn a_failing_git_command_names_the_command_and_stderr() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config = config(&tmp.path().join("data"));
    let spec = spec(
        &tmp.path().join("no-such-repo"),
        "story/x",
        kit_ref(tmp.path(), "v1"),
    );

    let err = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect_err("fails");

    let text = err.to_string();
    assert!(text.contains("git clone --mirror"), "{text}");
    assert!(text.contains("fatal"), "{text}");
}

fn make_kit_repo(dir: &Path) {
    let manifest = plugin_json("1.0.0");
    let manifest = (".claude-plugin/plugin.json", manifest.as_str());
    make_repo(dir, &[("VERSION", "one"), manifest]);
    git(dir, &["tag", "v1"]);
    commit_files(dir, &[("VERSION", "two")], "two");
    git(dir, &["tag", "v2"]);
}

// AC: TU-03.1
#[tokio::test]
async fn the_kit_is_checked_out_at_its_pinned_version() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let kit_src = tmp.path().join("kit");
    make_kit_repo(&kit_src);
    let config = config(&tmp.path().join("data"));

    let v1 = Kit::prepare(&config, &kit_ref(&kit_src, "v1"), &GitAuth::ambient())
        .await
        .expect("v1");
    let v2 = Kit::prepare(&config, &kit_ref(&kit_src, "v2"), &GitAuth::ambient())
        .await
        .expect("v2");

    assert_eq!(
        std::fs::read_to_string(v1.path().join("VERSION")).expect("read"),
        "one"
    );
    assert_eq!(
        std::fs::read_to_string(v2.path().join("VERSION")).expect("read"),
        "two"
    );
}

#[tokio::test]
async fn a_kit_version_is_cloned_once() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let kit_src = tmp.path().join("kit");
    make_kit_repo(&kit_src);
    let config = config(&tmp.path().join("data"));
    let reference = kit_ref(&kit_src, "v1");

    let first = Kit::prepare(&config, &reference, &GitAuth::ambient())
        .await
        .expect("first");
    // With the source gone, only an existing checkout can satisfy the next calls.
    std::fs::remove_dir_all(&kit_src).expect("remove source");
    let auth = GitAuth::ambient();
    let (a, b) = tokio::join!(
        Kit::prepare(&config, &reference, &auth),
        Kit::prepare(&config, &reference, &auth)
    );

    assert_eq!(a.expect("a").path(), first.path());
    assert_eq!(b.expect("b").path(), first.path());
}

#[tokio::test]
async fn the_kit_files_are_read_only() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let kit_src = tmp.path().join("kit");
    make_kit_repo(&kit_src);
    let config = config(&tmp.path().join("data"));

    let kit = Kit::prepare(&config, &kit_ref(&kit_src, "v1"), &GitAuth::ambient())
        .await
        .expect("prepare");

    let file = kit.path().join("VERSION");
    assert!(
        std::fs::metadata(&file)
            .expect("meta")
            .permissions()
            .readonly()
    );
    assert!(std::fs::write(&file, "changed").is_err());
}

#[tokio::test]
async fn a_kit_version_that_is_a_path_or_an_option_is_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let config = config(&tmp.path().join("data"));
    for version in ["../x", "a/b", "a\\b", "-x", "", ".", "..", "x.partial"] {
        let reference = KitRef {
            repository: "r".to_owned(),
            version: version.to_owned(),
        };
        assert!(
            Kit::prepare(&config, &reference, &GitAuth::ambient())
                .await
                .is_err(),
            "{version:?}"
        );
    }
}

#[tokio::test]
async fn a_stale_partial_mirror_does_not_break_the_first_prepare() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    let config = config(&tmp.path().join("data"));
    let spec = spec(&repo, "story/new", kit_ref(&repo, "v1"));
    let hash = loom_hash(&spec.repo_url);
    let partial = tmp
        .path()
        .join("data")
        .join("mirrors")
        .join(format!("{hash}.git.partial"));
    std::fs::create_dir_all(&partial).expect("partial dir");
    std::fs::write(partial.join("garbage"), "not a repository").expect("garbage");

    let ws = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("prepare");

    assert!(ws.path().join("a.txt").exists());
    assert!(!partial.exists());
}

// AC: TU-03.1
#[tokio::test]
async fn a_mirror_with_stale_lock_files_is_cloned_afresh() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    git(&repo, &["branch", "gone"]);
    let config = config(&tmp.path().join("data"));
    let spec = spec(&repo, "story/new", kit_ref(&repo, "v1"));
    let first = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("first");
    drop(first);
    // What a git killed mid-fetch leaves: lock files on the refs it was changing.
    let mirrors = tmp.path().join("data").join("mirrors");
    let mirror = mirrors.join(format!("{}.git", loom_hash(&spec.repo_url)));
    let main = git(&repo, &["symbolic-ref", "--short", "HEAD"]);
    std::fs::write(
        mirror
            .join("refs")
            .join("heads")
            .join(format!("{main}.lock")),
        "",
    )
    .expect("ref lock");
    std::fs::write(mirror.join("packed-refs.lock"), "").expect("packed-refs lock");
    commit_files(&repo, &[("b.txt", "b")], "later");
    git(&repo, &["branch", "-D", "gone"]);

    let second = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("the next prepare still works");

    assert!(second.path().join("b.txt").exists());
    assert!(!mirror.join("packed-refs.lock").exists(), "a fresh mirror");
    let left: Vec<String> = std::fs::read_dir(&mirrors)
        .expect("mirrors")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left.len(), 1, "only the mirror is left: {left:?}");
}

#[tokio::test]
async fn a_story_branch_or_url_that_looks_like_an_option_is_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    let config = config(&tmp.path().join("data"));

    let bad_branch = spec(&repo, "-x", kit_ref(&repo, "v1"));
    assert!(
        Workspace::prepare(&config, RunId::new(), &bad_branch, &GitAuth::ambient())
            .await
            .is_err()
    );
    let mut bad_url = spec(&repo, "story/x", kit_ref(&repo, "v1"));
    bad_url.repo_url = "--upload-pack=x".to_owned();
    assert!(
        Workspace::prepare(&config, RunId::new(), &bad_url, &GitAuth::ambient())
            .await
            .is_err()
    );
}

/// The mirror's directory name: the first 16 hex digits of the SHA-256 of the URL.
fn loom_hash(text: &str) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let mut out = String::new();
    for byte in Sha256::digest(text.as_bytes()).iter().take(8) {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

// AC: TU-03.1
#[tokio::test]
async fn sweep_removes_what_a_crash_left_and_the_next_prepare_works() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_kit_repo(&repo);
    let data = tmp.path().join("data");
    let config = config(&data);
    let spec = spec(&repo, "story/new", kit_ref(&repo, "v1"));
    let hash = loom_hash(&spec.repo_url);
    // What a crashed Loom leaves: a run's clone, a dead and a partial mirror, a partial kit.
    let crashed = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("prepare");
    let left_run = crashed.path().to_owned();
    drop(crashed);
    let mirrors = data.join("mirrors");
    let dead = mirrors.join(format!("{hash}.git.dead-1-2-3"));
    let partial = mirrors.join(format!("{hash}.git.partial"));
    let kit = Kit::prepare(&config, &kit_ref(&repo, "v1"), &GitAuth::ambient())
        .await
        .expect("kit");
    let kit_partial = kit.path().with_file_name("v2.partial");
    for dir in [&dead, &partial] {
        std::fs::create_dir_all(dir).expect("leftover dir");
        std::fs::write(dir.join("garbage"), "x").expect("garbage");
    }
    // A partial kit is made read-only before its rename.
    copy_tree(kit.path(), &kit_partial).expect("copy the kit");

    Workspace::sweep(&config, &HashSet::new())
        .await
        .expect("sweep");

    assert!(!left_run.exists(), "the run's clone is gone");
    assert!(!data.join("runs").exists(), "no run dir is left");
    assert!(
        !dead.exists() && !partial.exists(),
        "no dead or partial mirror"
    );
    assert!(!kit_partial.exists(), "no partial kit");
    assert!(kit.path().join("VERSION").exists(), "the kit stays");
    assert!(
        mirrors.join(format!("{hash}.git")).is_dir(),
        "the mirror stays"
    );
    let next = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("the next prepare works");
    assert!(next.path().join("VERSION").exists());
}

// A finished run's clone waits for its capture, also over a restart: it is found by the run's id, and
// the sweep leaves it alone when it is told to.
// AC: TU-05.4
#[tokio::test]
async fn sweep_keeps_the_clones_it_is_told_to_and_removes_every_other() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    let config = config(&tmp.path().join("data"));
    let spec = spec(&repo, "story/new", kit_ref(&repo, "v1"));
    let (kept, over) = (RunId::new(), RunId::new());
    for run in [kept, over] {
        let clone = Workspace::prepare(&config, run, &spec, &GitAuth::ambient())
            .await
            .expect("prepare");
        drop(clone.start());
        assert!(WorkerClone::ended(&config, run).is_some());
    }
    std::fs::write(run_dir(&config, over).with_file_name("stray"), "x").expect("a file");
    // A run without a clone in its directory has none.
    let bare = RunId::new();
    std::fs::create_dir_all(run_dir(&config, bare)).expect("a directory");
    assert!(WorkerClone::ended(&config, bare).is_none());

    Workspace::sweep(&config, &HashSet::from([kept]))
        .await
        .expect("sweep");

    assert!(WorkerClone::ended(&config, kept).is_some());
    assert!(run_dir(&config, kept).join("work/a.txt").is_file());
    assert!(WorkerClone::ended(&config, over).is_none());
    let left = std::fs::read_dir(tmp.path().join("data/runs"))
        .expect("runs")
        .count();
    assert_eq!(left, 1);
}

// AC: TU-03.1
#[tokio::test]
async fn sweep_keeps_the_run_dirs_when_the_config_keeps_them() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_kit_repo(&repo);
    let data = tmp.path().join("data");
    let mut config = config(&data);
    config.keep_run_dirs = true;
    let spec = spec(&repo, "story/new", kit_ref(&repo, "v1"));
    let kept = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("prepare");
    let partial = data
        .join("mirrors")
        .join(format!("{}.git.partial", loom_hash(&spec.repo_url)));
    std::fs::create_dir_all(&partial).expect("partial mirror");

    Workspace::sweep(&config, &HashSet::new())
        .await
        .expect("sweep");

    assert!(kept.path().join("VERSION").exists(), "the run dir stays");
    assert!(!partial.exists(), "a partial mirror is still swept");
}

/// Copies the tree at `from` to `to`, keeping each file's permissions.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Writes a commit without an author into `repo` (git's fsck refuses it: `missingAuthor`) and
/// points the branch `bad` at it.
fn corrupt_branch(repo: &Path) -> std::io::Result<()> {
    let tree = git(repo, &["rev-parse", "HEAD^{tree}"]);
    let parent = git(repo, &["rev-parse", "HEAD"]);
    let raw = format!("tree {tree}\nparent {parent}\ncommitter T <t@x> 0 +0000\n\nbad\n");
    let object = repo.join("bad-commit.txt");
    std::fs::write(&object, raw)?;
    let sha = git(
        repo,
        &[
            "hash-object",
            "-t",
            "commit",
            "-w",
            "--literally",
            "bad-commit.txt",
        ],
    );
    std::fs::remove_file(&object)?;
    git(repo, &["update-ref", "refs/heads/bad", &sha]);
    Ok(())
}

// The mirror takes objects from the network, so it checks them as Loom's inspection repositories
// do (spec P05 §10.10 H4): a corrupt object fails the fetch and the fresh clone after it.
#[tokio::test]
async fn the_mirror_refuses_a_corrupt_object() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    let config = config(&tmp.path().join("data"));
    let spec = spec(&repo, "story/new", kit_ref(&repo, "v1"));
    Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("a clean repository is mirrored");
    corrupt_branch(&repo).expect("the corrupt object is written");

    let refused = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient()).await;

    let why = format!("{:?}", refused.expect_err("the corrupt object is refused"));
    assert!(
        why.contains("missingAuthor") || why.to_lowercase().contains("fsck"),
        "{why}"
    );
}

// Whoever may push to the repository may push tags too, a worker among them. A tag that is named as
// a branch is for git must not keep every later run from starting.
// AC: TU-03.1
#[tokio::test]
async fn tags_named_as_loom_s_branches_do_not_keep_a_run_from_starting() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    let old = git(&repo, &["rev-parse", "HEAD"]);
    commit_files(&repo, &[("b.txt", "b")], "later");
    git(&repo, &["branch", "story/ED-1"]);
    for tag in [
        "origin/main",
        "main",
        "origin/story/ED-1",
        "story/ED-1",
        "story/ED-2",
    ] {
        git(&repo, &["tag", tag, &old]);
    }
    let config = config(&tmp.path().join("data"));

    for branch in ["story/ED-1", "story/ED-2"] {
        let spec = spec(&repo, branch, kit_ref(&repo, "v1"));
        let ws = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient())
            .await
            .expect("prepare");
        assert_eq!(
            git(ws.path(), &["symbolic-ref", "HEAD"]),
            format!("refs/heads/{branch}")
        );
        assert_eq!(
            git(ws.path(), &["rev-parse", "HEAD"]),
            git(&repo, &["rev-parse", "refs/heads/main"]),
            "{branch}"
        );
        assert_eq!(git(ws.path(), &["tag"]), "", "a run gets no tags");
    }
}

// AC: TU-05.4
#[tokio::test]
async fn a_default_branch_that_is_not_there_is_a_typed_error_and_leaves_no_run_dir() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a")]);
    let config = config(&tmp.path().join("data"));
    let mut spec = spec(&repo, "story/ED-12", kit_ref(&repo, "v1"));
    spec.default_branch = "no-such-branch".to_owned();
    let run = RunId::new();

    let error = Workspace::prepare(&config, run, &spec, &GitAuth::ambient()).await;

    assert!(
        matches!(&error, Err(WorkspaceError::NoDefaultBranch(branch)) if branch == "no-such-branch"),
        "{error:?}"
    );
    assert!(!run_dir(&config, run).exists());
}
