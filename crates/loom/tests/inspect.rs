//! Loom's inspection repository (spec §10.3, H1, H2, H5, H6): made and checked by Loom, filled
//! from P03's mirror and from a run's capture bundle, pushed from, and cleaned at a run's finish.
//! Bundles are made by this build's `loom kit capture` (through `LocalCapturer`) or, for the
//! hostile shapes, with plain git.
// Test code throughout.
#![cfg(test)]

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use loom::git_auth::GitAuth;
use loom::inspect::{
    FolderCommit, InspectError, InspectRepo, PushLimits, PushPaths, RunRefs, check_version,
    head_ref, made_ref, snapshot_ref, start_ref,
};
use loom_core::run::RunId;
use loom_gate::repo::RepoId;
use loom_run::capture::manifest::FORMAT;
use loom_run::capture::{Capture, CaptureLimits, CaptureSpec, Capturer, LocalCapturer, Manifest};
use loom_run::config::{KitRef, RunConfig, RunSpec};
use loom_run::workspace::{Workspace, mirror_path};

/// Runs git in `dir` with a fixed identity; its trimmed stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = git_out(dir, args);
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn git_out(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .expect("git runs")
}

/// Pipes `input` into `git <args>` in `dir`; its trimmed stdout.
fn git_in(dir: &Path, args: &[&str], input: &[u8]) -> String {
    use std::io::Write;
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("git runs");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input)
        .expect("write");
    let out = child.wait_with_output().expect("git ends");
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// Puts the branches of `mirror` into the inspection repository at `repo`, whose objects a test's
/// bundle needs.
fn branches_into(repo: &InspectRepo, mirror: &Path) {
    let mirror = mirror.display().to_string();
    let all = "+refs/heads/*:refs/remotes/origin/*";
    git(repo.path(), &["fetch", "-q", "--no-tags", &mirror, all]);
}

/// No refs.
const NONE: [String; 0] = [];

fn repo_id() -> RepoId {
    "acme/shop".parse().expect("a repo id")
}

/// A source repository with one commit on `main`, its mirror (as P03 keeps it), a data dir and
/// the inspection repository, refreshed from the mirror.
struct World {
    tmp: tempfile::TempDir,
    src: PathBuf,
    mirror: PathBuf,
    base: String,
    repo: InspectRepo,
}

impl World {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let src = tmp.path().join("src");
        std::fs::create_dir_all(&src).expect("src");
        git(&src, &["init", "-q", "-b", "main"]);
        std::fs::write(src.join("a.txt"), "a").expect("write");
        git(&src, &["add", "-A"]);
        git(&src, &["commit", "-q", "-m", "initial"]);
        let base = git(&src, &["rev-parse", "HEAD"]);
        let mirror = tmp.path().join("mirror.git");
        git(
            tmp.path(),
            &["clone", "-q", "--mirror", "src", "mirror.git"],
        );
        let repo = InspectRepo::open(&tmp.path().join("data"), &repo_id())
            .await
            .expect("the inspection repository");
        branches_into(&repo, &mirror);
        Self {
            tmp,
            src,
            mirror,
            base,
            repo,
        }
    }

    fn data(&self) -> PathBuf {
        self.tmp.path().join("data")
    }

    /// A commit in `src` on top of `parent` with a file `name`, not on any branch the mirror has.
    fn commit_on(&self, parent: &str, name: &str) -> String {
        let tree = self.tree_with(parent, name);
        git(&self.src, &["commit-tree", "-p", parent, "-m", name, &tree])
    }

    /// `parent`'s tree with a file `name` added.
    fn tree_with(&self, parent: &str, name: &str) -> String {
        let blob = git_in(
            &self.src,
            &["hash-object", "-w", "--stdin"],
            name.as_bytes(),
        );
        let listing = git(&self.src, &["ls-tree", parent]);
        let listing = format!("{listing}\n100644 blob {blob}\t{name}\n");
        git_in(&self.src, &["mktree"], listing.as_bytes())
    }

    /// A capture folder for `run` whose bundle holds `refs` (name, sha) with `base` as
    /// prerequisite, and whose manifest names `head` and `snapshot`.
    fn capture(&self, run: RunId, refs: &[(&str, &str)], head: &str, snapshot: &str) -> Capture {
        for (name, sha) in refs {
            git(&self.src, &["update-ref", name, sha]);
        }
        let dir = self.tmp.path().join("captures").join(run.to_string());
        std::fs::create_dir_all(&dir).expect("capture folder");
        let bundle = dir.join("run.bundle");
        let mut args = vec!["bundle", "create", "-q"];
        let bundle_arg = bundle.to_string_lossy().into_owned();
        args.push(&bundle_arg);
        args.extend(refs.iter().map(|(name, _)| *name));
        let exclude = format!("^{}", self.base);
        args.push(&exclude);
        git(&self.src, &args);
        for (name, _) in refs {
            git(&self.src, &["update-ref", "-d", name]);
        }
        self.manifest_capture(run, dir, head, snapshot)
    }

    fn manifest_capture(&self, run: RunId, dir: PathBuf, head: &str, snapshot: &str) -> Capture {
        Capture {
            dir,
            manifest: Manifest {
                format: FORMAT,
                run,
                base: self.base.clone(),
                head: head.to_owned(),
                snapshot: snapshot.to_owned(),
                logs: Vec::new(),
            },
        }
    }

    /// An honest capture of `run`: head on top of the base, the snapshot on top of head.
    fn honest(&self, run: RunId) -> (Capture, String, String) {
        let head = self.commit_on(&self.base, "b.txt");
        let snapshot = self.commit_on(&head, "c.txt");
        let capture = self.capture(
            run,
            &[("refs/loom/head", &head), ("refs/loom/snapshot", &snapshot)],
            &head,
            &snapshot,
        );
        (capture, head, snapshot)
    }

    /// The refs of the inspection repository under `prefix`.
    fn refs(&self, prefix: &str) -> Vec<String> {
        git(
            self.repo.path(),
            &["for-each-ref", "--format=%(refname)", prefix],
        )
        .lines()
        .map(str::to_owned)
        .collect()
    }

    fn scratch_is_empty(&self) -> bool {
        std::fs::read_dir(self.data().join("inspect/tmp/acme/shop"))
            .map_or(true, |mut entries| entries.next().is_none())
    }
}

fn refused(result: Result<loom::inspect::RunRefs, InspectError>) -> String {
    match result {
        Err(InspectError::Bundle(why) | InspectError::Rejected(why)) => why,
        other => panic!("not refused as a bundle: {other:?}"),
    }
}

#[tokio::test]
async fn open_makes_a_bare_repository_with_worker_data_made_inert() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = InspectRepo::open(tmp.path(), &repo_id())
        .await
        .expect("open");

    assert_eq!(repo.path(), tmp.path().join("inspect/acme/shop.git"));
    let path = repo.path();
    assert_eq!(git(path, &["rev-parse", "--is-bare-repository"]), "true");
    for (key, value) in [
        ("transfer.fsckObjects", "true"),
        ("fetch.fsckObjects", "true"),
        ("receive.fsckObjects", "true"),
        ("core.hooksPath", "/dev/null"),
        ("core.fsmonitor", "false"),
        ("core.attributesFile", "/dev/null"),
    ] {
        assert_eq!(git(path, &["config", "--local", key]), value, "{key}");
    }
    assert!(!path.join("info/attributes").exists());
    assert!(!path.join("hooks").exists(), "no template hooks");
    // Opening again finds it as it was made.
    InspectRepo::open(tmp.path(), &repo_id())
        .await
        .expect("reopen");
}

/// A change made to an inspection repository behind Loom's back.
type Tamper = &'static dyn Fn(&Path);

#[tokio::test]
async fn a_repository_that_is_no_longer_as_made_is_refused_on_open() {
    let tampers: [(&str, Tamper); 5] = [
        ("hooks", &|p| {
            git(p, &["config", "core.hooksPath", "hooks"]);
        }),
        ("fsck", &|p| {
            git(p, &["config", "fetch.fsckObjects", "false"]);
        }),
        ("filter", &|p| {
            git(p, &["config", "filter.x.smudge", "touch marker"]);
        }),
        ("alternates", &|p| {
            std::fs::create_dir_all(p.join("objects/info")).expect("dir");
            std::fs::write(p.join("objects/info/alternates"), "/elsewhere\n").expect("write");
        }),
        ("attributes", &|p| {
            std::fs::create_dir_all(p.join("info")).expect("dir");
            std::fs::write(p.join("info/attributes"), "* filter=x\n").expect("write");
        }),
    ];
    for (what, tamper) in tampers {
        let tmp = tempfile::tempdir().expect("tempdir");
        let repo = InspectRepo::open(tmp.path(), &repo_id())
            .await
            .expect("open");
        tamper(repo.path());
        let reopened = InspectRepo::open(tmp.path(), &repo_id()).await;
        assert!(
            matches!(reopened, Err(InspectError::Config(_))),
            "{what}: {reopened:?}"
        );
    }
}

#[tokio::test]
async fn a_repository_name_that_leaves_its_folder_is_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    for (owner, name) in [("..", "x"), ("a", ".."), ("a", ""), (".hidden", "x")] {
        let repo = RepoId {
            owner: owner.to_owned(),
            name: name.to_owned(),
        };
        let opened = InspectRepo::open(tmp.path(), &repo).await;
        assert!(
            matches!(opened, Err(InspectError::Name(_))),
            "{owner}/{name}"
        );
    }
}

// A run's capture is a bundle on top of its base, and it may be fetched hours later, by another
// process, when the mirror is gone or has moved on.
// AC: TU-05.4
#[tokio::test]
async fn the_base_of_a_run_is_pinned_from_the_mirror() {
    let world = World::new().await;
    let run = RunId::new();
    let fresh = InspectRepo::open(&world.data(), &"acme/other".parse().expect("a repo id"))
        .await
        .expect("open");
    assert!(!fresh.has_start(run, &world.base).await.expect("asked"));

    fresh
        .pin_start(run, &world.mirror, &world.base)
        .await
        .expect("pinned");

    let all = ["for-each-ref", "--format=%(refname) %(objectname)"];
    assert_eq!(
        git(fresh.path(), &all),
        format!("{} {}", start_ref(run), world.base),
        "and nothing else"
    );
    assert!(fresh.has_start(run, &world.base).await.expect("asked"));
    // Of another base it is not the pin.
    let other = "0".repeat(40);
    assert!(!fresh.has_start(run, &other).await.expect("asked"));
    // The mirror goes: the bundle has its prerequisite all the same.
    std::fs::remove_dir_all(&world.mirror).expect("remove the mirror");
    let (capture, head, _) = world.honest(run);
    let refs = fresh.fetch_bundle(&capture).await.expect("fetched");
    assert_eq!(refs.head, head);
    let unknown = "1".repeat(40);
    let gone = fresh.pin_start(RunId::new(), &world.mirror, &unknown).await;
    assert!(matches!(gone, Err(InspectError::Git(_))), "{gone:?}");
}

// A capture that was cut off after its fetch is made again, and one that is refused leaves nothing
// of its own: either way the base stays pinned.
// AC: TU-05.4
#[tokio::test]
async fn a_run_s_capture_is_dropped_without_its_pinned_base() {
    let world = World::new().await;
    let run = RunId::new();
    world
        .repo
        .pin_start(run, &world.mirror, &world.base)
        .await
        .expect("pinned");
    let (capture, head, snapshot) = world.honest(run);
    world.repo.fetch_bundle(&capture).await.expect("fetch");
    let found = world.repo.refs_of(&capture.manifest).await.expect("read");
    assert_eq!(found, Some(RunRefs { head, snapshot }));

    world.repo.drop_capture(run).await.expect("drop");

    assert_eq!(world.refs("refs/runs/"), [start_ref(run)]);
    let found = world.repo.refs_of(&capture.manifest).await.expect("read");
    assert_eq!(found, None);
    world.repo.fetch_bundle(&capture).await.expect("again");
    // Refs of another capture than the manifest's are none.
    let mut other = capture.manifest.clone();
    other.head.clone_from(&capture.manifest.snapshot);
    assert_eq!(world.repo.refs_of(&other).await.expect("read"), None);
    world.repo.drop_capture(run).await.expect("drop");
    let lying = Capture {
        manifest: other,
        ..capture
    };
    let refused = world.repo.fetch_bundle(&lying).await;
    assert!(
        matches!(refused, Err(InspectError::Rejected(_))),
        "{refused:?}"
    );
    assert_eq!(world.refs("refs/runs/"), [start_ref(run)]);
    world.repo.drop_run(run).await.expect("drop all of it");
    assert_eq!(world.refs("refs/runs/"), NONE);
}

/// A run's clone made by P03's workspace, with one commit of the worker and an uncommitted file,
/// captured by this build's `loom kit capture`.
async fn captured_run(tmp: &Path) -> (PathBuf, String, Capture, String) {
    let repo = tmp.join("repo");
    std::fs::create_dir_all(&repo).expect("repo");
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a").expect("write");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "initial"]);
    let data = tmp.join("data");
    let config = RunConfig::from_toml(&format!(
        "data_dir = '{}'\nimage = 'img'\nproxy_image = 'proxy'\n",
        data.display()
    ))
    .expect("config");
    let url = repo.display().to_string();
    let spec = RunSpec {
        story_key: "ED-12".to_owned(),
        repo_url: url.clone(),
        repo_slug: "o/n".to_owned(),
        component: Some("c".to_owned()),
        story_branch: "story/ED-12".to_owned(),
        default_branch: "main".to_owned(),
        kit: KitRef {
            repository: url.clone(),
            version: "main".to_owned(),
        },
        kit_slug: "k/kit".to_owned(),
        prompt: "go".to_owned(),
        model: None,
        extra_args: Vec::new(),
        caps: loom_run::caps::Caps::default(),
        env: BTreeMap::new(),
        mounts: Vec::new(),
    };
    let run = RunId::new();
    let clone = Workspace::prepare(&config, run, &spec, &GitAuth::ambient())
        .await
        .expect("the clone");
    let base = clone.git(&["rev-parse", "HEAD"]).await.expect("the base");
    let path = clone.path().to_owned();
    std::fs::write(path.join("b.txt"), "b").expect("write");
    git(&path, &["add", "-A"]);
    git(&path, &["commit", "-q", "-m", "feat: b"]);
    std::fs::write(path.join("c.txt"), "uncommitted").expect("write");
    let head = git(&path, &["rev-parse", "HEAD"]);
    let work = clone.start();
    let capture = LocalCapturer::new(env!("CARGO_BIN_EXE_loom"))
        .capture(&CaptureSpec {
            run,
            work: &work,
            out: data.join("captures").join(run.to_string()),
            base,
            branch: "story/ED-12".to_owned(),
            limits: CaptureLimits::default(),
        })
        .await
        .expect("the capture");
    (data, url, capture, head)
}

// AC: TU-05.1
#[tokio::test(flavor = "multi_thread")]
async fn a_runs_capture_is_fetched_into_its_refs_and_checked() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (data, url, capture, head) = captured_run(tmp.path()).await;
    let repo = InspectRepo::open(&data, &repo_id()).await.expect("open");
    let base = capture.manifest.base.clone();
    repo.pin_start(capture.manifest.run, &mirror_path(&data, &url), &base)
        .await
        .expect("the base is pinned");

    let refs = repo.fetch_bundle(&capture).await.expect("the fetch");

    let run = capture.manifest.run;
    assert_eq!(refs.head, head);
    assert_eq!(refs.snapshot, capture.manifest.snapshot);
    let path = repo.path();
    assert_eq!(git(path, &["rev-parse", &head_ref(run)]), head);
    assert_eq!(git(path, &["rev-parse", &snapshot_ref(run)]), refs.snapshot);
    // The snapshot holds the uncommitted file, head does not.
    let snapshot_file = format!("{}:c.txt", snapshot_ref(run));
    assert_eq!(
        git(path, &["cat-file", "-p", &snapshot_file]),
        "uncommitted"
    );
    let head_file = format!("{}:c.txt", head_ref(run));
    assert!(
        !git_out(path, &["cat-file", "-e", &head_file])
            .status
            .success()
    );
}

#[tokio::test]
async fn a_bundle_over_its_cap_is_refused() {
    let world = World::new().await;
    let (capture, _, _) = world.honest(RunId::new());
    let size = std::fs::metadata(capture.dir.join("run.bundle"))
        .expect("bundle")
        .len();
    let small = world.repo.clone().with_limits(CaptureLimits {
        max_bundle_bytes: size - 1,
        ..CaptureLimits::default()
    });

    let why = refused(small.fetch_bundle(&capture).await);

    assert!(why.contains("more than"), "{why}");
    assert_eq!(world.refs("refs/runs/"), NONE);
    assert!(world.scratch_is_empty(), "the copy is removed");
}

#[tokio::test]
async fn a_corrupt_object_is_refused_by_fsck() {
    let world = World::new().await;
    let run = RunId::new();
    // A commit without an author: git's fsck refuses it (`missingAuthor`).
    let tree = git(
        &world.src,
        &["rev-parse", &format!("{}^{{tree}}", world.base)],
    );
    let raw = format!(
        "tree {tree}\nparent {}\ncommitter T <t@x> 0 +0000\n\nbad\n",
        world.base
    );
    let head = git_in(
        &world.src,
        &[
            "hash-object",
            "-t",
            "commit",
            "-w",
            "--literally",
            "--stdin",
        ],
        raw.as_bytes(),
    );
    let snapshot = world.commit_on(&head, "c.txt");
    let capture = world.capture(
        run,
        &[("refs/loom/head", &head), ("refs/loom/snapshot", &snapshot)],
        &head,
        &snapshot,
    );

    let why = refused(world.repo.fetch_bundle(&capture).await);

    assert!(
        why.to_lowercase().contains("fsck") || why.contains("missingAuthor"),
        "{why}"
    );
    assert_eq!(world.refs("refs/runs/"), NONE);
}

#[tokio::test]
async fn a_manifest_whose_shas_differ_from_the_bundles_refs_is_refused() {
    let world = World::new().await;
    let run = RunId::new();
    let (mut capture, head, _) = world.honest(run);
    let other = world.commit_on(&world.base, "other.txt");
    capture.manifest.head = other;

    let why = refused(world.repo.fetch_bundle(&capture).await);

    assert!(why.contains("the manifest names"), "{why}");
    assert_eq!(
        world.refs("refs/runs/"),
        NONE,
        "the refused refs are deleted"
    );
    // The same for the snapshot.
    let run = RunId::new();
    let (mut capture, _, _) = world.honest(run);
    capture.manifest.snapshot = world.commit_on(&head, "other.txt");
    let why = refused(world.repo.fetch_bundle(&capture).await);
    assert!(why.contains("snapshot"), "{why}");
}

// AC: TU-05.2
#[tokio::test]
async fn push_sends_a_runs_head_to_the_branch_of_a_remote() {
    let world = World::new().await;
    let run = RunId::new();
    let (capture, head, _) = world.honest(run);
    world.repo.fetch_bundle(&capture).await.expect("fetch");
    let remote = world.tmp.path().join("remote.git");
    git(world.tmp.path(), &["init", "-q", "--bare", "remote.git"]);
    let url = remote.to_string_lossy().into_owned();
    // A token only in git's environment; a local remote doesn't ask for it.
    let auth =
        GitAuth::with_token_var("T").with_env_source(|n| (n == "T").then(|| "s3cr3t".into()));

    let limits = PushLimits {
        base: &world.base,
        paths: PushPaths::Files(vec!["b.txt"]),
    };

    let changed = world
        .repo
        .push(&url, &head_ref(run), "story/ED-12", &limits, None, &auth)
        .await
        .expect("the push");

    assert_eq!(git(&remote, &["rev-parse", "refs/heads/story/ED-12"]), head);
    assert_eq!(changed, ["b.txt"]);
    // What git would read otherwise than meant is refused before git runs.
    for (url, rev, branch) in [
        ("--upload-pack=x", head_ref(run).as_str(), "b"),
        (url.as_str(), "--all", "b"),
        (url.as_str(), "+x", "b"),
        (url.as_str(), "a:refs/heads/main", "b"),
        (url.as_str(), head.as_str(), "-b"),
        (url.as_str(), head.as_str(), "a..b"),
        (url.as_str(), head.as_str(), ""),
        // A rev that names no commit here.
        (url.as_str(), "refs/runs/none/head", "b"),
    ] {
        let pushed = world
            .repo
            .push(url, rev, branch, &limits, None, &auth)
            .await;
        assert!(
            matches!(pushed, Err(InspectError::Name(_))),
            "{url} {rev} {branch}: {pushed:?}"
        );
    }
}

#[tokio::test]
async fn a_bundle_file_without_a_bundle_header_is_refused() {
    let world = World::new().await;
    let run = RunId::new();
    let (capture, _, _) = world.honest(run);
    std::fs::write(capture.dir.join("run.bundle"), "not a bundle\n").expect("write");

    let why = refused(world.repo.fetch_bundle(&capture).await);

    assert!(why.contains("bundle header"), "{why}");
    assert!(world.scratch_is_empty());
}

#[tokio::test]
async fn a_bundle_that_is_a_directory_holding_a_repository_is_refused() {
    let world = World::new().await;
    let run = RunId::new();
    let (capture, _, _) = world.honest(run);
    let bundle = capture.dir.join("run.bundle");
    std::fs::remove_file(&bundle).expect("remove");
    // A repository that holds the manifest's commits: git's local transport would serve it.
    git(
        world.tmp.path(),
        &["clone", "-q", "--bare", "src", &bundle.to_string_lossy()],
    );

    let why = refused(world.repo.fetch_bundle(&capture).await);

    assert!(why.contains("not a regular file"), "{why}");
    assert_eq!(world.refs("refs/runs/"), NONE);
}

#[cfg(unix)]
#[tokio::test]
async fn a_bundle_that_is_a_link_or_a_fifo_is_refused() {
    let world = World::new().await;
    let run = RunId::new();
    let (capture, _, _) = world.honest(run);
    let bundle = capture.dir.join("run.bundle");
    let real = world.tmp.path().join("real.bundle");
    std::fs::rename(&bundle, &real).expect("move");
    std::os::unix::fs::symlink(&real, &bundle).expect("link");

    let why = refused(world.repo.fetch_bundle(&capture).await);
    assert!(why.contains("link"), "{why}");

    std::fs::remove_file(&bundle).expect("unlink");
    let made = Command::new("mkfifo")
        .arg(&bundle)
        .status()
        .expect("mkfifo");
    assert!(made.success());
    let why = refused(
        tokio::time::timeout(Duration::from_secs(30), world.repo.fetch_bundle(&capture))
            .await
            .expect("a FIFO is not waited on"),
    );
    assert!(why.contains("not a regular file"), "{why}");
    assert_eq!(world.refs("refs/runs/"), NONE);
}

#[tokio::test]
async fn a_tree_with_an_entry_named_dot_git_is_refused_by_fsck() {
    let world = World::new().await;
    let run = RunId::new();
    let tree = world.tree_with(&world.base, ".git");
    let head = git(
        &world.src,
        &["commit-tree", "-p", &world.base, "-m", "bad", &tree],
    );
    let snapshot = world.commit_on(&head, "c.txt");
    let capture = world.capture(
        run,
        &[("refs/loom/head", &head), ("refs/loom/snapshot", &snapshot)],
        &head,
        &snapshot,
    );

    let why = refused(world.repo.fetch_bundle(&capture).await);

    assert!(why.contains("hasDotgit"), "{why}");
    assert_eq!(world.refs("refs/runs/"), NONE);
}

#[test]
fn loom_serve_refuses_a_host_git_older_than_2_48() {
    for old in ["git version 2.47.2", "git version 2.39.5 (Apple Git-154)"] {
        let error = check_version(old).expect_err(old).to_string();
        assert!(error.contains("needs git 2.48 or newer"), "{error}");
    }
    assert!(check_version("git version 2.48.0").is_ok());
}

#[tokio::test]
async fn this_hosts_git_passes_the_check_loom_serve_makes() {
    loom::inspect::check_host()
        .await
        .expect("git 2.48 or newer");
}

#[tokio::test]
async fn only_the_two_refs_of_a_bundle_are_stored() {
    let world = World::new().await;
    let run = RunId::new();
    let head = world.commit_on(&world.base, "b.txt");
    let snapshot = world.commit_on(&head, "c.txt");
    let extra = world.commit_on(&world.base, "extra.txt");
    let capture = world.capture(
        run,
        &[
            ("refs/loom/head", &head),
            ("refs/loom/snapshot", &snapshot),
            ("refs/loom/extra", &extra),
            ("refs/heads/main", &extra),
            ("refs/tags/v1", &extra),
        ],
        &head,
        &snapshot,
    );

    world.repo.fetch_bundle(&capture).await.expect("fetch");

    let mut all = world.refs("refs/");
    all.sort();
    assert_eq!(
        all,
        [
            "refs/remotes/origin/main".to_owned(),
            head_ref(run),
            snapshot_ref(run),
        ]
    );
}

#[tokio::test]
async fn a_snapshot_whose_parent_is_not_head_is_refused() {
    let world = World::new().await;
    let run = RunId::new();
    let head = world.commit_on(&world.base, "b.txt");
    // The snapshot sits on the base, not on head.
    let snapshot = world.commit_on(&world.base, "c.txt");
    let capture = world.capture(
        run,
        &[("refs/loom/head", &head), ("refs/loom/snapshot", &snapshot)],
        &head,
        &snapshot,
    );

    let why = refused(world.repo.fetch_bundle(&capture).await);

    assert!(why.contains("parents"), "{why}");
    assert_eq!(world.refs("refs/runs/"), NONE);
}

#[tokio::test]
async fn a_manifest_head_at_the_base_with_a_snapshot_on_another_commit_is_refused() {
    let world = World::new().await;
    let run = RunId::new();
    // The manifest says nothing was committed (head == base), but the snapshot sits on a commit
    // that is not the base: no head ref is in the bundle, and none may be made up.
    let other = world.commit_on(&world.base, "b.txt");
    let snapshot = world.commit_on(&other, "c.txt");
    let base = world.base.clone();
    let capture = world.capture(run, &[("refs/loom/snapshot", &snapshot)], &base, &snapshot);

    let why = refused(world.repo.fetch_bundle(&capture).await);

    assert!(why.contains("parents"), "{why}");
    assert_eq!(world.refs("refs/runs/"), NONE);
}

#[tokio::test]
async fn a_head_that_does_not_descend_from_the_base_is_refused() {
    let world = World::new().await;
    let run = RunId::new();
    // A root commit of its own, in a bundle with no prerequisite.
    let tree = world.tree_with(&world.base, "b.txt");
    let head = git(&world.src, &["commit-tree", "-m", "root", &tree]);
    let snapshot = world.commit_on(&head, "c.txt");
    git(&world.src, &["update-ref", "refs/loom/head", &head]);
    git(&world.src, &["update-ref", "refs/loom/snapshot", &snapshot]);
    let dir = world.tmp.path().join("captures").join(run.to_string());
    std::fs::create_dir_all(&dir).expect("dir");
    let bundle = dir.join("run.bundle").to_string_lossy().into_owned();
    git(
        &world.src,
        &[
            "bundle",
            "create",
            "-q",
            &bundle,
            "refs/loom/head",
            "refs/loom/snapshot",
        ],
    );
    let capture = world.manifest_capture(run, dir, &head, &snapshot);

    let why = refused(world.repo.fetch_bundle(&capture).await);

    assert!(why.contains("does not descend from the base"), "{why}");
    assert_eq!(world.refs("refs/runs/"), NONE);
}

#[tokio::test]
async fn a_ref_that_holds_a_tag_and_not_a_commit_is_refused() {
    let world = World::new().await;
    let run = RunId::new();
    let head = world.commit_on(&world.base, "b.txt");
    let snapshot = world.commit_on(&head, "c.txt");
    git(&world.src, &["tag", "-a", "-m", "t", "loom-tag", &head]);
    let tag = git(&world.src, &["rev-parse", "refs/tags/loom-tag"]);
    let capture = world.capture(
        run,
        &[("refs/loom/head", &tag), ("refs/loom/snapshot", &snapshot)],
        &tag,
        &snapshot,
    );

    let why = refused(world.repo.fetch_bundle(&capture).await);

    assert!(why.contains("is not a commit"), "{why}");
    assert_eq!(world.refs("refs/runs/"), NONE);
}

#[tokio::test]
async fn a_run_is_fetched_once_and_a_second_fetch_leaves_its_refs_alone() {
    let world = World::new().await;
    let run = RunId::new();
    let (capture, head, _) = world.honest(run);
    world
        .repo
        .fetch_bundle(&capture)
        .await
        .expect("the first fetch");

    let again = world.repo.fetch_bundle(&capture).await;

    assert!(
        matches!(&again, Err(InspectError::Config(why)) if why.contains("fetched already")),
        "{again:?}"
    );
    assert_eq!(world.refs("refs/runs/"), [head_ref(run), snapshot_ref(run)]);
    assert_eq!(git(world.repo.path(), &["rev-parse", &head_ref(run)]), head);
}

#[tokio::test]
async fn open_removes_the_copies_a_crash_left() {
    let world = World::new().await;
    let scratch = world.data().join("inspect/tmp/acme/shop");
    std::fs::create_dir_all(&scratch).expect("scratch");
    std::fs::write(scratch.join(".tmpLEFT"), "half a bundle").expect("write");

    InspectRepo::open(&world.data(), &repo_id())
        .await
        .expect("reopen");

    assert!(world.scratch_is_empty());
}

#[tokio::test]
async fn a_finished_runs_refs_are_deleted() {
    let world = World::new().await;
    let (one, two) = (RunId::new(), RunId::new());
    let (capture, _, _) = world.honest(one);
    world.repo.fetch_bundle(&capture).await.expect("fetch one");
    let (capture, _, _) = world.honest(two);
    world.repo.fetch_bundle(&capture).await.expect("fetch two");

    world.repo.drop_run(one).await.expect("drop");

    assert_eq!(world.refs("refs/runs/"), [head_ref(two), snapshot_ref(two)]);
    world
        .repo
        .drop_run(one)
        .await
        .expect("dropping again is no error");
}

// Finished work waits in there for its verdict: what the sweep is told to keep it never touches, and
// everything else goes.
// AC: TU-05.4
#[tokio::test]
async fn the_sweep_after_a_restart_keeps_the_unclosed_runs_and_drops_every_other() {
    let world = World::new().await;
    let (kept, over) = (RunId::new(), RunId::new());
    for run in [kept, over] {
        world
            .repo
            .pin_start(run, &world.mirror, &world.base)
            .await
            .expect("pinned");
        let (capture, _, _) = world.honest(run);
        world.repo.fetch_bundle(&capture).await.expect("fetch");
    }
    let captures = world.data().join("captures");
    for name in [kept.to_string(), over.to_string(), "leftover".to_owned()] {
        std::fs::create_dir_all(captures.join(&name)).expect("folder");
        std::fs::write(captures.join(&name).join("run.bundle"), "x").expect("file");
    }
    std::fs::write(captures.join("stray"), "x").expect("file");
    // What a git that was killed left would stop every later fetch of the kept run.
    let lock = world.repo.path().join("packed-refs.lock");
    std::fs::write(&lock, "").expect("lock");
    let keep = HashSet::from([kept]);

    loom::inspect::sweep_runs(&world.data(), &keep)
        .await
        .expect("sweep");

    let mut refs = vec![head_ref(kept), snapshot_ref(kept), start_ref(kept)];
    refs.sort();
    assert_eq!(world.refs("refs/runs/"), refs);
    assert!(!lock.exists());
    let left: Vec<_> = std::fs::read_dir(&captures)
        .expect("captures")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, [kept.to_string()]);
    assert!(captures.join(kept.to_string()).join("run.bundle").is_file());

    // Closed by the next start: now it goes too.
    loom::inspect::sweep_runs(&world.data(), &HashSet::new())
        .await
        .expect("sweep");
    assert_eq!(world.refs("refs/runs/"), NONE);
    assert!(!captures.exists());
    // Nothing to sweep is no error, and the mirror's branches stay.
    loom::inspect::sweep_runs(&world.data(), &keep)
        .await
        .expect("again");
    let empty = tempfile::tempdir().expect("tempdir");
    loom::inspect::sweep_runs(empty.path(), &keep)
        .await
        .expect("empty");
    assert_ne!(world.refs("refs/remotes/origin/"), Vec::<String>::new());
}

/// Loses the object `id` of the repository at `repo`, as a disk does. What its fetches packed is
/// unpacked first, so that only the one goes.
fn lose_object(repo: &Path, id: &str) {
    for entry in std::fs::read_dir(repo.join("objects/pack")).expect("packs") {
        let path = entry.expect("entry").path();
        let bytes = std::fs::read(&path).expect("read");
        std::fs::remove_file(&path).expect("remove");
        if path.extension().is_some_and(|e| e == "pack") {
            git_in(repo, &["unpack-objects", "-q"], &bytes);
        }
    }
    let (dir, file) = id.split_at(2);
    std::fs::remove_file(repo.join("objects").join(dir).join(file)).expect("a loose object");
}

// The ref is not the commit: a repository that lost it has no base for the run's bundle.
// AC: TU-05.4
#[tokio::test]
async fn a_pinned_base_whose_commit_is_gone_is_not_there() {
    let world = World::new().await;
    let run = RunId::new();
    let pinned = world.repo.pin_start(run, &world.mirror, &world.base).await;
    pinned.expect("pinned");
    let (capture, _, _) = world.honest(run);
    world.repo.fetch_bundle(&capture).await.expect("fetch");

    lose_object(world.repo.path(), &capture.manifest.head);
    let refs = world.repo.refs_of(&capture.manifest).await.expect("read");
    lose_object(world.repo.path(), &world.base);
    let start = world.repo.has_start(run, &world.base).await.expect("asked");

    assert_eq!((refs, start), (None, false));
}

// A bundle names what it changed by what was there. A repository that lost that fails the fetch, which
// is not the worker's doing. It is made again at a start, as its kept runs come back from their
// captures and from GitHub.
// AC: TU-05.4
#[tokio::test]
async fn a_repository_that_lost_an_object_is_not_the_bundle_s_fault_and_the_sweep_remakes_it() {
    let mut world = World::new().await;
    let lines = |changed: usize| -> String {
        let lines: Vec<String> = (0..500).map(|n| format!("{n} {}", n == changed)).collect();
        lines.join(
            "
",
        )
    };
    let commit = |lines: String| {
        std::fs::write(world.src.join("long.txt"), lines).expect("write");
        git(&world.src, &["add", "-A"]);
        git(&world.src, &["commit", "-q", "-m", "long"]);
        git(&world.src, &["rev-parse", "HEAD"])
    };
    let base = commit(lines(500));
    git(&world.mirror, &["fetch", "-q"]);
    let head = commit(lines(250));
    world.base = base;
    let run = RunId::new();
    let pinned = world.repo.pin_start(run, &world.mirror, &world.base).await;
    pinned.expect("pinned");
    let snapshot = world.commit_on(&head, "c.txt");
    let refs = [
        ("refs/loom/head", head.as_str()),
        ("refs/loom/snapshot", snapshot.as_str()),
    ];
    let capture = world.capture(run, &refs, &head, &snapshot);
    let keep = HashSet::from([run]);
    loom::inspect::sweep_runs(&world.data(), &keep)
        .await
        .expect("sweep");
    assert!(world.repo.path().exists(), "it is whole");

    let long = format!("{}:long.txt", world.base);
    lose_object(world.repo.path(), &git(&world.src, &["rev-parse", &long]));
    let broken = world.repo.fetch_bundle(&capture).await;

    assert!(matches!(broken, Err(InspectError::Config(_))), "{broken:?}");
    loom::inspect::sweep_runs(&world.data(), &keep)
        .await
        .expect("sweep");
    assert!(!world.repo.path().exists());
}

// A capture folder is the worker's to write: a directory closed to its owner stops no sweep.
#[cfg(unix)]
#[tokio::test]
async fn the_sweep_removes_a_capture_folder_with_a_closed_directory() {
    use std::os::unix::fs::PermissionsExt;
    let data = tempfile::tempdir().expect("tempdir");
    let closed = data.path().join("captures/run/closed");
    std::fs::create_dir_all(closed.join("inner")).expect("folder");
    std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).expect("chmod");

    loom::inspect::sweep_runs(data.path(), &HashSet::new())
        .await
        .expect("sweep");

    assert!(!data.path().join("captures").exists());
}

// The repository is a cache: what a killed git left in it is no reason for a manual repair.
#[tokio::test]
async fn the_sweep_deletes_an_inspection_repository_it_cannot_open_or_clean() {
    let world = World::new().await;
    let (capture, _, _) = world.honest(RunId::new());
    world.repo.fetch_bundle(&capture).await.expect("fetch");
    let path = world.repo.path().to_owned();
    // No leftover of a git: a lock that is a folder.
    std::fs::create_dir(path.join("packed-refs.lock")).expect("lock");

    loom::inspect::sweep_runs(&world.data(), &HashSet::new())
        .await
        .expect("sweep");

    assert!(!path.exists(), "a repository that cannot be cleaned");
    std::fs::create_dir_all(&path).expect("folder");
    std::fs::write(path.join("config"), "[broken").expect("config");
    loom::inspect::sweep_runs(&world.data(), &HashSet::new())
        .await
        .expect("sweep");
    assert!(!path.exists(), "a repository that does not open");
    InspectRepo::open(&world.data(), &repo_id())
        .await
        .expect("it is made again");
}

#[tokio::test]
async fn a_sweep_that_cannot_remove_the_captures_says_so() {
    let data = tempfile::tempdir().expect("tempdir");
    std::fs::write(data.path().join("captures"), "a file, not a folder").expect("file");

    let error = loom::inspect::sweep_runs(data.path(), &HashSet::new()).await;

    assert!(matches!(error, Err(InspectError::Io { .. })), "{error:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn fetches_into_one_repository_run_one_after_the_other() {
    let world = World::new().await;
    let run = RunId::new();
    let (capture, _, _) = world.honest(run);
    // Another opening of the same repository shares its lock.
    let other = InspectRepo::open(&world.data(), &repo_id())
        .await
        .expect("open");
    let held = world.repo.lock().await;

    let waiting =
        tokio::time::timeout(Duration::from_millis(500), other.fetch_bundle(&capture)).await;
    assert!(
        waiting.is_err(),
        "the fetch ran beside a holder of the lock"
    );
    assert_eq!(world.refs("refs/runs/"), NONE);

    drop(held);
    other.fetch_bundle(&capture).await.expect("the fetch");
    assert_eq!(world.refs("refs/runs/").len(), 2);
}

// H4: a link or a submodule on an allowed path is not the document the role writes: whoever reads
// the pushed branch would follow it somewhere else.
// AC: TU-05.1
#[tokio::test]
async fn a_push_of_a_symlink_or_a_gitlink_is_refused_also_when_a_later_commit_removes_it() {
    let world = World::new().await;
    let src = &world.src;
    let blob = git(src, &["rev-parse", &format!("{}:a.txt", world.base)]);
    let limits = PushLimits {
        base: &world.base,
        paths: PushPaths::Files(vec!["docs/design.md"]),
    };
    for (mode, id) in [("120000", &blob), ("160000", &world.base)] {
        let entry = format!("{mode},{id},docs/design.md");
        git(src, &["read-tree", &world.base]);
        git(src, &["update-index", "--add", "--cacheinfo", &entry]);
        let tree = git(src, &["write-tree"]);
        let linked = git(src, &["commit-tree", "-m", "l", "-p", &world.base, &tree]);
        let base_tree = format!("{}^{{tree}}", world.base);
        let gone = git(src, &["commit-tree", "-m", "g", "-p", &linked, &base_tree]);
        git(
            world.repo.path(),
            &["fetch", "-q", &src.to_string_lossy(), &gone],
        );
        for rev in [&linked, &gone] {
            let why = refused_push(world.repo.check_push(rev, &limits).await);
            assert!(
                why.contains("docs/design.md") && why.contains("plain file"),
                "{mode}: {why}"
            );
        }
    }
}

/// A bare remote in `world`'s folder, for pushes; its url.
fn remote_of(world: &World, name: &str) -> String {
    git(world.tmp.path(), &["init", "-q", "--bare", name]);
    world.tmp.path().join(name).to_string_lossy().into_owned()
}

/// The reason of a refused push.
fn refused_push(result: Result<Vec<String>, InspectError>) -> String {
    match result {
        Err(InspectError::Refused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

// H4: what a push may carry is checked before git pushes anything, and a refusal names why.
// AC: TU-05.1
#[tokio::test]
async fn a_push_outside_its_limits_is_refused_and_pushes_nothing() {
    let world = World::new().await;
    let run = RunId::new();
    let (capture, head, _) = world.honest(run);
    world.repo.fetch_bundle(&capture).await.expect("fetch");
    let url = remote_of(&world, "remote.git");
    let auth = GitAuth::ambient();
    let remote = world.tmp.path().join("remote.git");
    let pushed = |branch: &str| {
        git_out(
            &remote,
            &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
        )
        .status
        .success()
    };

    // A path outside the role's list.
    let only_design = PushLimits {
        base: &world.base,
        paths: PushPaths::Files(vec!["docs/design.md"]),
    };
    let why = refused_push(
        world
            .repo
            .push(&url, &head_ref(run), "outside", &only_design, None, &auth)
            .await,
    );
    assert!(why.contains("outside") && why.contains("b.txt"), "{why}");
    assert!(!pushed("outside"));
    let under = PushLimits {
        base: &world.base,
        paths: PushPaths::Under("tickets"),
    };
    let why = refused_push(world.repo.check_push(&head, &under).await);
    assert!(why.contains("`tickets/`") && why.contains("b.txt"), "{why}");

    // A head that does not descend from the base.
    let other_root = {
        let tree = world.tree_with(&world.base, "x.txt");
        git(&world.src, &["commit-tree", "-m", "root", &tree])
    };
    let stray = world.commit_on(&other_root, "y.txt");
    // Into the inspection repository as plain objects, as a fetch would have left them.
    git(
        world.repo.path(),
        &["fetch", "-q", &world.src.to_string_lossy(), &stray],
    );
    let all = PushLimits {
        base: &world.base,
        paths: PushPaths::Files(vec!["a.txt", "b.txt", "x.txt", "y.txt"]),
    };
    let why = refused_push(world.repo.check_push(&stray, &all).await);
    assert!(why.contains("does not descend from the base"), "{why}");

    // A merge commit in the range.
    let side = world.commit_on(&world.base, "x.txt");
    let tree = world.tree_with(&head, "x.txt");
    let merge = git(
        &world.src,
        &[
            "commit-tree",
            "-p",
            &head,
            "-p",
            &side,
            "-m",
            "merge",
            &tree,
        ],
    );
    git(
        world.repo.path(),
        &["fetch", "-q", &world.src.to_string_lossy(), &merge],
    );
    let why = refused_push(world.repo.check_push(&merge, &all).await);
    assert!(
        why.contains("merge commits") && why.contains(&merge),
        "{why}"
    );
    let refused = world
        .repo
        .push(&url, &merge, "merged", &all, None, &auth)
        .await;
    assert!(
        matches!(refused, Err(InspectError::Refused(_))),
        "{refused:?}"
    );
    assert!(!pushed("merged"));

    // A base the repository does not have is Loom's error, not a refusal.
    let unknown = PushLimits {
        base: "0123456789012345678901234567890123456789",
        paths: PushPaths::Files(vec!["b.txt"]),
    };
    let missing = world.repo.check_push(&head, &unknown).await;
    assert!(matches!(missing, Err(InspectError::Git(_))), "{missing:?}");

    // Within the limits, the changed paths come back.
    let changed = world.repo.check_push(&head, &all).await.expect("allowed");
    assert_eq!(changed, ["b.txt"]);
}

// H11: Loom's commit of one folder of an export writes its files' bytes as they are, whatever the
// export's `.gitattributes` say, and keeps every other entry of head, mode and all.
// AC: TU-05.6
#[tokio::test]
async fn a_folder_commit_keeps_the_bytes_and_every_other_entry_of_head() {
    let world = World::new().await;
    let run = RunId::new();
    // Head: an executable script, attributes that would rewrite text, and the folder's files.
    let head = {
        let dir = world.tmp.path().join("work");
        git(world.tmp.path(), &["clone", "-q", "src", "work"]);
        std::fs::write(dir.join(".gitattributes"), "* text eol=crlf ident\n").expect("attrs");
        std::fs::write(dir.join("run.sh"), "#!/bin/sh\n").expect("script");
        std::fs::create_dir_all(dir.join("e/tickets")).expect("folder");
        std::fs::write(dir.join("e/tickets/old.md"), "old\n").expect("old");
        std::fs::write(dir.join("e/tickets/gone.md"), "gone\n").expect("gone");
        std::fs::write(dir.join("e/tickets/tool.sh"), "#!/bin/sh\n").expect("tool");
        git(&dir, &["add", "-A"]);
        git(&dir, &["update-index", "--chmod=+x", "run.sh"]);
        git(&dir, &["update-index", "--chmod=+x", "e/tickets/tool.sh"]);
        git(&dir, &["commit", "-q", "-m", "head"]);
        git(&dir, &["push", "-q", "origin", "HEAD:refs/heads/work"]);
        git(&dir, &["rev-parse", "HEAD"])
    };
    git(
        world.tmp.path(),
        &[
            "--git-dir",
            "mirror.git",
            "fetch",
            "-q",
            "origin",
            "+refs/heads/*:refs/heads/*",
        ],
    );
    branches_into(&world.repo, &world.mirror);
    // The export: the head's files as Loom changed them, CRLF and an expanded `$Id` included.
    let export = world.tmp.path().join("export");
    std::fs::create_dir_all(export.join("e/tickets/new")).expect("export");
    std::fs::write(export.join(".gitattributes"), "* text eol=crlf ident\n").expect("attrs");
    std::fs::write(export.join("run.sh"), "changed outside the folder\n").expect("outside");
    std::fs::write(
        export.join("e/tickets/old.md"),
        "old\r\nkey: X-1 $Id: kept $\n",
    )
    .expect("old");
    std::fs::write(export.join("e/tickets/new/story.md"), "new\n").expect("new");
    std::fs::write(export.join("e/tickets/tool.sh"), "#!/bin/sh\necho\n").expect("tool");

    let keys = FolderCommit {
        run,
        head: &head,
        export: &export,
        folder: "e/tickets/",
        message: &["feat: slice", "Loom-Run: 1"],
        identity: Some(("Loom Test", "loom@example.test")),
    };
    let made = world.repo.commit_folder(&keys).await.expect("the commit");
    // A finish that is repeated a moment later pushes the same commit, not a sibling of it.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let again = world.repo.commit_folder(&keys).await.expect("the same");
    assert_eq!(again, made);

    let repo = world.repo.path();
    assert_eq!(git(repo, &["rev-parse", &made_ref(run)]), made);
    assert_eq!(git(repo, &["rev-parse", &format!("{made}^")]), head);
    assert_eq!(
        git(repo, &["log", "-1", "--format=%an <%ae>|%B", &made]),
        "Loom Test <loom@example.test>|feat: slice\n\nLoom-Run: 1"
    );
    let shown = git_out(repo, &["show", &format!("{made}:e/tickets/old.md")]).stdout;
    assert_eq!(shown, b"old\r\nkey: X-1 $Id: kept $\n", "bytes as written");
    assert_eq!(
        git(repo, &["show", &format!("{made}:e/tickets/new/story.md")]),
        "new"
    );
    let changed = git(repo, &["diff", "--name-status", &head, &made]);
    assert_eq!(
        changed.lines().collect::<Vec<_>>(),
        [
            "D\te/tickets/gone.md",
            "A\te/tickets/new/story.md",
            "M\te/tickets/old.md",
            "M\te/tickets/tool.sh"
        ]
    );
    // A changed file keeps its executable mode; a new one is a plain file.
    assert!(git(repo, &["ls-tree", &made, "--", "e/tickets/tool.sh"]).starts_with("100755"));
    assert!(git(repo, &["ls-tree", &made, "--", "e/tickets/new/story.md"]).starts_with("100644"));
    // Outside the folder every entry is head's, mode included.
    for path in ["run.sh", ".gitattributes", "a.txt"] {
        assert_eq!(
            git(repo, &["ls-tree", &made, "--", path]),
            git(repo, &["ls-tree", &head, "--", path]),
            "{path}"
        );
    }
    assert!(git(repo, &["ls-tree", &made, "--", "run.sh"]).starts_with("100755"));

    // An export without the folder removes every file of it, and only those.
    let without = world.tmp.path().join("without");
    std::fs::create_dir_all(&without).expect("without");
    let emptied = world
        .repo
        .commit_folder(&FolderCommit {
            run: RunId::new(),
            head: &head,
            export: &without,
            folder: "e/tickets",
            message: &["feat: slice"],
            identity: Some(("Loom Test", "loom@example.test")),
        })
        .await
        .expect("the removal");
    assert_eq!(
        git(
            repo,
            &["ls-tree", "-r", "--name-only", &emptied, "--", "e/"]
        ),
        ""
    );
    assert!(git(repo, &["ls-tree", &emptied, "--", "run.sh"]).starts_with("100755"));

    // A folder as head has it makes no commit.
    let same = world.tmp.path().join("same");
    std::fs::create_dir_all(same.join("e/tickets")).expect("same");
    std::fs::write(same.join("e/tickets/old.md"), "old\n").expect("old");
    std::fs::write(same.join("e/tickets/gone.md"), "gone\n").expect("gone");
    std::fs::write(same.join("e/tickets/tool.sh"), "#!/bin/sh\n").expect("tool");
    let unchanged = world
        .repo
        .commit_folder(&FolderCommit {
            run: RunId::new(),
            head: &head,
            export: &same,
            folder: "e/tickets",
            message: &["feat: slice"],
            identity: None,
        })
        .await
        .expect("nothing to commit");
    assert_eq!(unchanged, head);
    // Other content is another commit.
    std::fs::write(
        export.join("e/tickets/new/story.md"),
        "newer
",
    )
    .expect("newer");
    let other = world.repo.commit_folder(&keys).await.expect("another");
    assert_ne!(other, made);
}

/// A tree in `dir` that nests one subtree `width` times on each of `depth` levels: a few KiB of
/// objects that list as `width ^ depth` files.
fn tree_bomb(dir: &Path, width: usize, depth: usize) -> String {
    let blob = git_in(dir, &["hash-object", "-w", "--stdin"], b"x");
    let mut entry = ("100644", "blob", blob);
    for _ in 0..depth {
        let mut listing = String::new();
        for i in 0..width {
            let _ = writeln!(listing, "{} {} {}\tn{i}", entry.0, entry.1, entry.2);
        }
        let tree = git_in(dir, &["mktree"], listing.as_bytes());
        entry = ("040000", "tree", tree);
    }
    entry.2
}

/// A commit in `world.src` on `parent` whose tree is `parent`'s with `tree` at `name/`.
fn commit_with_tree(world: &World, parent: &str, name: &str, tree: &str) -> String {
    let listing = git(&world.src, &["ls-tree", parent]);
    let listing = format!("{listing}\n040000 tree {tree}\t{name}\n");
    let full = git_in(&world.src, &["mktree"], listing.as_bytes());
    git(
        &world.src,
        &["commit-tree", "-p", parent, "-m", name, &full],
    )
}

// H4: every commit of the range is checked, not only the net diff: a workflow added and then
// deleted again is still refused.
// AC: TU-05.1
#[tokio::test]
async fn a_path_added_and_removed_again_in_the_range_is_still_refused() {
    let world = World::new().await;
    let added = world.commit_on(&world.base, "b.txt");
    let with_workflow = {
        let tree = world.tree_with(&added, "x.yml");
        git(
            &world.src,
            &["commit-tree", "-p", &added, "-m", "add", &tree],
        )
    };
    let reverted = {
        let tree = git(&world.src, &["rev-parse", &format!("{added}^{{tree}}")]);
        git(
            &world.src,
            &["commit-tree", "-p", &with_workflow, "-m", "revert", &tree],
        )
    };
    git(
        world.repo.path(),
        &["fetch", "-q", &world.src.to_string_lossy(), &reverted],
    );
    let limits = PushLimits {
        base: &world.base,
        paths: PushPaths::Files(vec!["b.txt"]),
    };
    assert_eq!(
        git(
            world.repo.path(),
            &["diff", "--name-only", &world.base, &reverted]
        ),
        "b.txt",
        "the net diff alone looks harmless"
    );

    let why = refused_push(world.repo.check_push(&reverted, &limits).await);

    assert!(why.contains("outside") && why.contains("x.yml"), "{why}");
}

// H5: a tree bomb in a pushed range or in head's folder is refused after the first entries past
// the bound, without listing it (it would list 20^10 paths).
// AC: TU-05.1
#[tokio::test]
async fn a_tree_bomb_is_refused_by_the_push_check_and_the_folder_commit() {
    let world = World::new().await;
    let bomb = tree_bomb(&world.src, 20, 10);
    let head = commit_with_tree(&world, &world.base, "tickets", &bomb);
    git(
        world.repo.path(),
        &["fetch", "-q", &world.src.to_string_lossy(), &head],
    );
    let limits = PushLimits {
        base: &world.base,
        paths: PushPaths::Under("tickets"),
    };
    let started = std::time::Instant::now();

    let why = refused_push(world.repo.check_push(&head, &limits).await);
    assert!(why.contains("more than"), "{why}");

    let export = world.tmp.path().join("empty-export");
    std::fs::create_dir_all(&export).expect("export");
    let refused = world
        .repo
        .commit_folder(&FolderCommit {
            run: RunId::new(),
            head: &head,
            export: &export,
            folder: "tickets",
            message: &["feat: slice"],
            identity: None,
        })
        .await;
    assert!(
        matches!(&refused, Err(InspectError::Refused(why)) if why.contains("more than")),
        "{refused:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
}

// H4: a path is git's, spaces and all: `design.md ` or ` design.md` is not the allowed
// `design.md`.
// AC: TU-05.1
#[tokio::test]
async fn a_path_that_differs_from_an_allowed_one_by_spaces_is_refused() {
    let world = World::new().await;
    for name in ["design.md ", " design.md"] {
        let head = world.commit_on(&world.base, name);
        git(
            world.repo.path(),
            &["fetch", "-q", &world.src.to_string_lossy(), &head],
        );
        let limits = PushLimits {
            base: &world.base,
            paths: PushPaths::Files(vec!["design.md"]),
        };

        let why = refused_push(world.repo.check_push(&head, &limits).await);

        assert!(why.contains(&format!(": {name}")), "{why:?}");
    }
}

// H4: a push carries at most `MAX_RANGE_COMMITS` commits; the listing of the range stops at the
// first commit past it.
// AC: TU-05.1
#[tokio::test]
async fn a_range_of_more_commits_than_loom_pushes_is_refused() {
    let world = World::new().await;
    // 1001 empty commits on the base, made in one `fast-import`.
    let mut stream = String::new();
    for i in 0..=loom::inspect::MAX_RANGE_COMMITS {
        let from = if i == 0 {
            format!("from {}\n", world.base)
        } else {
            String::new()
        };
        let _ = write!(
            stream,
            "commit refs/heads/long\ncommitter T <t@x> 0 +0000\ndata 1\nc\n{from}\n"
        );
    }
    git_in(&world.src, &["fast-import", "--quiet"], stream.as_bytes());
    let tip = git(&world.src, &["rev-parse", "refs/heads/long"]);
    git(
        world.repo.path(),
        &["fetch", "-q", &world.src.to_string_lossy(), &tip],
    );
    let limits = PushLimits {
        base: &world.base,
        paths: PushPaths::Files(Vec::new()),
    };

    let why = refused_push(world.repo.check_push(&tip, &limits).await);

    assert!(
        why.contains("commits") && why.contains("more than 1000"),
        "{why}"
    );
}

// R-f: what a reset would drop, and which run each commit names; the hook's trailer is read as git
// reads trailers, never from the subject or the middle of a message.
// AC: TU-05.4
#[tokio::test]
async fn the_commits_a_reset_would_drop_are_listed_with_the_runs_they_name() {
    let world = World::new().await;
    let src = &world.src;
    let tree = world.tree_with(&world.base, "x.txt");
    let on = |parent: &str, message: &str| {
        git(src, &["commit-tree", "-m", message, "-p", parent, &tree])
    };
    let by_run = on(&world.base, "feat: x\n\nLoom-Story: S\nLoom-Run: r1");
    let person = on(&by_run, "docs: Loom-Run: r1 did this\n\nAnd more text.");
    git(
        world.repo.path(),
        &["fetch", "-q", &src.to_string_lossy(), &person],
    );
    let dropped = world.repo.dropped(&person, &[&world.base]).await;
    let dropped = dropped.expect("the listing");
    let seen: Vec<(&str, usize)> = dropped
        .iter()
        .map(|c| (c.sha.as_str(), c.runs.len()))
        .collect();
    assert_eq!(seen, [(person.as_str(), 0), (by_run.as_str(), 1)]);
    assert_eq!(dropped[1].runs, ["r1"]);
    let none = world.repo.dropped(&by_run, &[&person]).await.expect("none");
    assert!(none.is_empty(), "{none:?}");
    let bad = world.repo.dropped("--all", &[]).await;
    assert!(matches!(bad, Err(InspectError::Name(_))), "{bad:?}");
}

// What a merge would make is told without making it: no ref moves, and a conflict is an answer.
// AC: TU-05.6
#[tokio::test]
async fn the_tree_of_a_merge_holds_both_sides_and_a_conflict_has_none() {
    let world = World::new().await;
    let ours = world.commit_on(&world.base, "ours.txt");
    let theirs = world.commit_on(&world.base, "theirs.txt");
    // Both add `ours.txt`, each with its own bytes.
    let blob = git_in(&world.src, &["hash-object", "-w", "--stdin"], b"other");
    let listing = format!(
        "{}\n100644 blob {blob}\tours.txt\n",
        git(&world.src, &["ls-tree", &world.base])
    );
    let tree = git_in(&world.src, &["mktree"], listing.as_bytes());
    let clashing = git(
        &world.src,
        &["commit-tree", "-p", &world.base, "-m", "clash", &tree],
    );
    for (name, sha) in [("ours", &ours), ("theirs", &theirs), ("clash", &clashing)] {
        git(&world.src, &["branch", name, sha]);
    }
    git(&world.mirror, &["fetch", "-q", "origin"]);
    branches_into(&world.repo, &world.mirror);
    let refs = git(world.repo.path(), &["for-each-ref"]);

    let merged = world.repo.merged_tree(&ours, &theirs).await.expect("tree");
    let merged = merged.expect("no conflict");
    let files = git(world.repo.path(), &["ls-tree", "--name-only", &merged]);
    assert_eq!(files, "a.txt\nours.txt\ntheirs.txt");
    assert_eq!(
        world
            .repo
            .merged_tree(&ours, &clashing)
            .await
            .expect("told"),
        None
    );
    assert_eq!(git(world.repo.path(), &["for-each-ref"]), refs);
    let missing = "0123456789012345678901234567890123456789";
    let unknown = world.repo.merged_tree(&ours, missing).await;
    assert!(matches!(unknown, Err(InspectError::Git(_))), "{unknown:?}");
    let named = world.repo.merged_tree("main", &ours).await;
    assert!(matches!(named, Err(InspectError::Name(_))), "{named:?}");
}

// The manifest is the worker's word: what is no sha never reaches git, and a base that Loom's
// repository does not have is no base.
// AC: TU-05.2
#[tokio::test]
async fn a_manifest_with_no_sha_or_an_unknown_base_is_refused() {
    let world = World::new().await;
    for what in ["base", "head", "snapshot"] {
        let run = RunId::new();
        let (mut capture, _, _) = world.honest(run);
        let bad = "--upload-pack=x".to_owned();
        match what {
            "base" => capture.manifest.base = bad,
            "head" => capture.manifest.head = bad,
            _ => capture.manifest.snapshot = bad,
        }
        let why = refused(world.repo.fetch_bundle(&capture).await);
        assert!(
            why.contains(&format!("the manifest's {what}")) && why.contains("is not a sha"),
            "{why}"
        );
    }
    // A run that says it committed nothing: its head is the base it names.
    let run = RunId::new();
    let (mut capture, _, _) = world.honest(run);
    let unknown = "0123456789012345678901234567890123456789".to_owned();
    capture.manifest.base.clone_from(&unknown);
    capture.manifest.head = unknown;
    let why = refused(world.repo.fetch_bundle(&capture).await);
    assert!(why.contains("the base is not in the repository"), "{why}");
    assert_eq!(world.refs("refs/runs/"), NONE);
}
