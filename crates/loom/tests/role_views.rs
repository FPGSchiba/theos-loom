//! The role checks on both views of a run (decision 0058, spec §10.4 and §10.6): the clone
//! (`CloneView`, the container's) and the same run captured into Loom's inspection repository
//! (`CapturedView`, the host's).
//!
//! Every case of `loom-run`'s `kit_checks` (the file `role_cases/cases.rs`) runs here through a
//! harness that checks the clone, then captures it with this build's `loom kit capture`, fetches
//! the bundle into an inspection repository and checks that, and requires one answer from both.
//! The tests after the cases are about the views themselves.
// Test code throughout.
#![cfg(test)]

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use loom::inspect::InspectRepo;
use loom::verdict::{CapturedView, ViewCaps};
use loom_core::kit::Role;
use loom_core::run::RunId;
use loom_gate::repo::RepoId;
use loom_run::capture::{self, CaptureLimits};
use loom_run::check::{self, CheckError, CloneView, PrLookup, RepoView, Report, Rev};

#[path = "../../loom-run/tests/role_cases/cases.rs"]
mod cases;

/// The caps the captured views of the shared cases read under.
const CAPS: ViewCaps = ViewCaps {
    max_document_bytes: 1024 * 1024,
    max_log_bytes: 16 * 1024 * 1024,
};

fn run_async<T>(future: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(future)
}

/// Runs git in `dir` and returns its trimmed stdout; `None` when it fails.
fn git_try(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .expect("git runs");
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn git(dir: &Path, args: &[&str]) -> String {
    git_try(dir, args).unwrap_or_else(|| panic!("git {args:?} failed in {}", dir.display()))
}

/// A run of the clone at `dir`, captured: its view and what it holds.
struct Captured {
    view: CapturedView,
    repo: InspectRepo,
    refs: loom::inspect::RunRefs,
    capture: capture::Capture,
    base: String,
    // Keeps the inspection repository and the capture folder.
    _tmp: tempfile::TempDir,
}

/// Captures the clone at `dir` the way a run is: this build's `loom kit capture` in the clone, its
/// folder read, its bundle fetched into a fresh inspection repository whose mirror holds the base.
/// The base is the clone's seed (`merge-base HEAD origin/HEAD`) or else its first commit.
fn capture(dir: &Path, caps: ViewCaps) -> Captured {
    let branch = git(dir, &["symbolic-ref", "--short", "HEAD"]);
    let base = git_try(dir, &["merge-base", "HEAD", "refs/remotes/origin/HEAD"])
        .or_else(|| git_try(dir, &["rev-list", "--max-parents=0", "HEAD"]))
        .and_then(|shas| shas.lines().next().map(str::to_owned))
        .expect("a base commit");
    let tmp = tempfile::tempdir().expect("tempdir");
    let mirror = tmp.path().join("mirror.git");
    git(tmp.path(), &["init", "-q", "--bare", "mirror.git"]);
    git(
        dir,
        &[
            "push",
            "-q",
            &mirror.display().to_string(),
            &format!("{base}:refs/heads/main"),
        ],
    );
    let run = RunId::new();
    let out = tmp.path().join("captures").join(run.to_string());
    let output = Command::new(env!("CARGO_BIN_EXE_loom"))
        .current_dir(dir)
        .args(["kit", "capture", "--out"])
        .arg(&out)
        .args(["--base", &base, "--branch", &branch])
        .args(["--run", &run.to_string(), "--max-log-bytes"])
        .arg(caps.max_log_bytes.to_string())
        .output()
        .expect("loom runs");
    assert!(
        output.status.success(),
        "loom kit capture: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let limits = CaptureLimits::default();
    let capture = capture::read(&out, run, &base, &limits).expect("the capture folder");
    let repo_id: RepoId = "acme/shop".parse().expect("a repo id");
    let (repo, refs) = run_async(async {
        let repo = InspectRepo::open(&tmp.path().join("data"), &repo_id)
            .await
            .expect("the inspection repository");
        repo.pin_start(run, &mirror, &base).await.expect("pinned");
        let refs = repo.fetch_bundle(&capture).await.expect("the bundle");
        (repo, refs)
    });
    Captured {
        view: CapturedView::new(repo.clone(), refs.clone(), capture.clone(), caps),
        repo,
        refs,
        capture,
        base,
        _tmp: tmp,
    }
}

/// The tip of `branch` on the remote `origin` of the clone at `dir`, by `ls-remote`; `None` when
/// the clone has no remote or the remote no such branch.
fn remote_tip(dir: &Path, branch: &str) -> Option<String> {
    let url = git_try(dir, &["config", "--get", "remote.origin.url"])?;
    let listed = git(dir, &["ls-remote", &url, &format!("refs/heads/{branch}")]);
    listed.split_whitespace().next().map(str::to_owned)
}

/// How the shared cases run a check: on the clone and on the captured run, with one answer.
mod harness {
    use super::*;

    pub fn run(
        role: Role,
        brief: &loom_core::kit::Brief,
        work: &Path,
        answered: Option<usize>,
    ) -> Result<Report, CheckError> {
        run_with(role, brief, work, answered, &|_| {
            Err(CheckError::Gh("no pull request lookup in this case".into()))
        })
    }

    pub fn run_with(
        role: Role,
        brief: &loom_core::kit::Brief,
        work: &Path,
        answered: Option<usize>,
        pr: PrLookup<'_>,
    ) -> Result<Report, CheckError> {
        let on_clone = check::run_with(role, brief, work, answered, pr);
        let on_capture = on_capture(role, brief, work, answered, pr);
        match (on_clone, on_capture) {
            (Ok(clone), Ok(captured)) => {
                assert_eq!(clone, captured, "the clone and the capture disagree");
                Ok(clone)
            }
            (Err(clone), Err(captured)) => {
                assert_eq!(clone.to_string(), captured.to_string());
                Err(clone)
            }
            (clone, captured) => {
                panic!("the clone and the capture disagree: {clone:?} / {captured:?}")
            }
        }
    }

    fn on_capture(
        role: Role,
        brief: &loom_core::kit::Brief,
        work: &Path,
        answered: Option<usize>,
        pr: PrLookup<'_>,
    ) -> Result<Report, CheckError> {
        if brief.role != role {
            return check::run_view(role, brief, &NoView, answered);
        }
        // A slicer's clone is its output folder.
        let dir = match role {
            Role::Slicer => check::output_dir(brief, work)?,
            Role::Refiner | Role::Implementer => work.to_path_buf(),
        };
        let kept = capture(&dir, CAPS);
        let mut captured = kept.view;
        match role {
            Role::Implementer => {
                let branch = git(&dir, &["symbolic-ref", "--short", "HEAD"]);
                captured = captured
                    .with_pr(pr(&dir)?)
                    .with_tip(remote_tip(&dir, &branch));
            }
            Role::Slicer => captured = run_async(captured.with_plan_tree())?,
            Role::Refiner => {}
        }
        check::run_view(role, brief, &captured, answered)
    }

    /// A view for a case whose brief is of the wrong role: the check refuses before it reads.
    struct NoView;

    impl RepoView for NoView {
        fn head(&self) -> Result<String, CheckError> {
            unreachable!("the check refuses first")
        }
        fn dirty_paths(&self) -> Result<Vec<String>, CheckError> {
            unreachable!("the check refuses first")
        }
        fn blob_at(&self, _: Rev, _: &str) -> Result<Option<Vec<u8>>, CheckError> {
            unreachable!("the check refuses first")
        }
        fn base(&self) -> Result<Option<String>, CheckError> {
            unreachable!("the check refuses first")
        }
        fn added_paths(&self, _: &str) -> Result<BTreeSet<String>, CheckError> {
            unreachable!("the check refuses first")
        }
        fn log_bytes(&self, _: &str) -> Result<Vec<u8>, CheckError> {
            unreachable!("the check refuses first")
        }
        fn pr(&self) -> Result<Option<check::PrView>, CheckError> {
            unreachable!("the check refuses first")
        }
        fn remote_tip(&self) -> Result<Option<String>, CheckError> {
            unreachable!("the check refuses first")
        }
        fn plan_tree(&self) -> Result<Result<check::PlanTree, String>, CheckError> {
            unreachable!("the check refuses first")
        }
        fn base_tree(&self, _: &str) -> Result<check::PlanTree, CheckError> {
            unreachable!("the check refuses first")
        }
    }
}

// --- the views themselves ---

type TestResult = Result<(), Box<dyn std::error::Error>>;

/// A repo with a committed design and plan, a captured copy of it, and the clone's view.
fn both(dir: &Path) -> (Captured, CloneView<'static>) {
    (capture(dir, CAPS), CloneView::new(dir))
}

fn names(paths: Vec<String>) -> Vec<String> {
    let mut paths = paths;
    paths.sort();
    paths
}

// AC: TU-05.1
#[test]
fn clean_means_head_and_snapshot_have_equal_trees() -> TestResult {
    let dir = cases::refined("d.md", "p.md")?;
    let (captured, clone) = both(dir.path());
    for view in [&captured.view as &dyn RepoView, &clone] {
        assert!(view.is_clean()?);
        assert_eq!(view.dirty_paths()?, Vec::<String>::new());
    }
    // A change after the last commit, and a new file: snapshot differs from head.
    cases::write(dir.path(), "p.md", "changed\n")?;
    cases::write(dir.path(), "new/x.txt", "x")?;
    let (captured, clone) = both(dir.path());
    for view in [&captured.view as &dyn RepoView, &clone] {
        assert!(!view.is_clean()?);
        assert_eq!(names(view.dirty_paths()?), ["new/x.txt", "p.md"]);
    }
    // The captured head is the clone's head, and the captured base the seed.
    assert_eq!(captured.view.head()?, clone.head()?);
    assert_eq!(captured.view.base()?, Some(captured.base.clone()));
    Ok(())
}

// AC: TU-05.1
#[test]
fn a_run_that_committed_nothing_has_its_head_at_the_base() -> TestResult {
    let dir = cases::refined("d.md", "p.md")?;
    let (captured, clone) = both(dir.path());
    assert_eq!(captured.view.head()?, captured.base);
    assert_eq!(captured.view.head()?, clone.head()?);
    Ok(())
}

// AC: TU-05.1
#[test]
fn committed_means_the_blob_is_the_same_at_head_and_in_the_snapshot() -> TestResult {
    let dir = cases::refined("d.md", "p.md")?;
    cases::write(dir.path(), "q.md", "untracked\n")?;
    let (captured, clone) = both(dir.path());
    for view in [&captured.view as &dyn RepoView, &clone] {
        let at = |rev, path| view.blob_at(rev, path);
        assert_eq!(at(Rev::Head, "d.md")?, at(Rev::Snapshot, "d.md")?);
        assert!(at(Rev::Head, "d.md")?.is_some());
        // Untracked: in the snapshot, not at head.
        assert_eq!(at(Rev::Head, "q.md")?, None);
        assert_eq!(at(Rev::Snapshot, "q.md")?, Some(b"untracked\n".to_vec()));
        assert_eq!(at(Rev::Snapshot, "nope.md")?, None);
        // A folder is no document.
        assert_eq!(at(Rev::Head, "")?, None);
    }
    // Changed after its commit: the two blobs differ.
    cases::write(dir.path(), "d.md", "later\n")?;
    let (captured, clone) = both(dir.path());
    for view in [&captured.view as &dyn RepoView, &clone] {
        assert_ne!(
            view.blob_at(Rev::Head, "d.md")?,
            view.blob_at(Rev::Snapshot, "d.md")?
        );
        assert_eq!(
            view.blob_at(Rev::Snapshot, "d.md")?,
            Some(b"later\n".to_vec())
        );
    }
    for view in [&captured.view as &dyn RepoView, &clone] {
        for bad in ["../x.md", "/etc/passwd"] {
            assert!(
                matches!(
                    view.blob_at(Rev::Head, bad),
                    Err(CheckError::OutsideWork { .. })
                ),
                "{bad}"
            );
        }
    }
    Ok(())
}

// AC: TU-05.6
#[test]
fn the_slicers_added_paths_are_the_diff_of_base_and_snapshot() -> TestResult {
    let dir = cases::planning_copy()?;
    // One new story committed, the other left untracked.
    cases::git(dir.path(), &["add", "--", cases::NEW_A])?;
    cases::git(dir.path(), &["commit", "-q", "-m", "a"])?;
    let (captured, clone) = both(dir.path());
    let expected: BTreeSet<String> = [cases::NEW_A, cases::NEW_Z]
        .map(str::to_owned)
        .into_iter()
        .collect();
    for view in [&captured.view as &dyn RepoView, &clone] {
        let base = view.base()?.expect("a base");
        assert_eq!(view.added_paths(&base)?, expected);
    }
    // The captured base is the seed, not the head the slicer committed.
    assert_ne!(captured.view.base()?, Some(captured.view.head()?));
    assert!(matches!(
        captured.view.added_paths("--upload-pack=x"),
        Err(CheckError::Git(_))
    ));
    Ok(())
}

// AC: TU-05.1
#[test]
fn logs_come_from_the_capture_and_a_missing_one_is_empty() -> TestResult {
    use loom_run::dispatch::{self, Entry, Template};
    let dir = cases::refined("d.md", "p.md")?;
    let entry = Entry {
        role: Role::Implementer,
        template: Template::TaskReviewer,
        allowed: true,
        at: "2026-01-01T00:00:00Z".into(),
    };
    dispatch::append(dir.path(), &entry)?;
    let (captured, clone) = both(dir.path());
    for view in [&captured.view as &dyn RepoView, &clone] {
        let lines = view.log::<serde_json::Value>("dispatches.jsonl")?;
        assert_eq!(lines.len(), 1);
        assert_eq!(dispatch::entries(lines)?, std::slice::from_ref(&entry));
        assert_eq!(view.log_bytes("skills.jsonl")?.len(), 0);
    }
    Ok(())
}

// AC: TU-05.1
#[test]
fn a_document_over_the_cap_is_a_failure_naming_the_cap() -> TestResult {
    let dir = cases::refined("d.md", "p.md")?;
    let cap = 10;
    let small = ViewCaps {
        max_document_bytes: cap,
        ..CAPS
    };
    let kept = capture(dir.path(), small);
    let captured = kept.view;
    let clone = CloneView::new(dir.path()).with_max_document_bytes(cap);
    let brief = cases::refiner_brief("d.md", "p.md");
    for view in [&captured as &dyn RepoView, &clone] {
        for rev in [Rev::Head, Rev::Snapshot] {
            assert!(
                matches!(
                    view.blob_at(rev, "d.md"),
                    Err(CheckError::DocumentTooBig { cap: 10, .. })
                ),
                "{rev:?}"
            );
        }
        let report = check::run_view(Role::Refiner, &brief, view, Some(0))?;
        let what: Vec<&str> = report.failures.iter().map(|f| f.what.as_str()).collect();
        assert_eq!(what.len(), 2, "{what:?}");
        assert!(
            what.iter()
                .all(|w| w.contains("bigger than 10 bytes") && w.contains("max_document_bytes")),
            "{what:?}"
        );
    }
    Ok(())
}

// AC: TU-05.1
#[test]
fn pushed_is_what_github_says_not_the_clones_tracking_ref() -> TestResult {
    let (dir, remote) = pushed()?;
    let branch = git(dir.path(), &["symbolic-ref", "--short", "HEAD"]);
    let url = remote.path().display().to_string();
    // Somebody else moves the remote's branch; the clone's `origin/<branch>` still says it is at
    // head.
    let other = tempfile::tempdir()?;
    git(other.path(), &["clone", "-q", &url, "."]);
    cases::write(other.path(), "other.txt", "x")?;
    git(other.path(), &["add", "-A"]);
    git(other.path(), &["commit", "-q", "-m", "other"]);
    git(other.path(), &["push", "-q", "origin", &branch]);
    assert_ne!(
        remote_tip(dir.path(), &branch),
        Some(git(dir.path(), &["rev-parse", "HEAD"]))
    );
    let clone = CloneView::new(dir.path());
    assert_eq!(clone.remote_tip()?, Some(clone.head()?));

    let kept = capture(dir.path(), CAPS);
    let captured = kept.view.with_pr(None);
    // As the driver does: Loom asks the remote, and gives the view the answer.
    #[cfg(unix)]
    let captured = captured.with_tip(run_async(loom::step::Remote::ambient().tip(&url, &branch))?);
    #[cfg(not(unix))]
    let captured = captured.with_tip(remote_tip(dir.path(), &branch));
    assert_ne!(captured.remote_tip()?, Some(captured.head()?));
    let report = check::run_view(Role::Implementer, &implementer_brief(), &captured, None)?;
    assert!(
        report
            .failures
            .iter()
            .any(|f| f.what.contains("not pushed") && f.what.contains("not at HEAD")),
        "{:?}",
        report.failures
    );
    // The clone's own check is satisfied by its stale tracking ref: the difference the capture
    // exists for.
    let report = check::run_view(
        Role::Implementer,
        &implementer_brief(),
        &clone.with_pr(&|_| Ok(None)),
        None,
    )?;
    assert!(
        !report
            .failures
            .iter()
            .any(|f| f.what.contains("not pushed")),
        "{:?}",
        report.failures
    );
    Ok(())
}

/// A view that was not asked for a fact does not make one up.
#[test]
fn a_fact_never_loaded_is_an_error_not_a_default() -> TestResult {
    let dir = cases::refined("d.md", "p.md")?;
    let kept = capture(dir.path(), CAPS);
    let view = kept.view;
    for result in [
        view.pr().map(|_| ()),
        view.remote_tip().map(|_| ()),
        view.plan_tree().map(|_| ()),
    ] {
        assert!(
            matches!(result, Err(CheckError::NotLoaded(_))),
            "{result:?}"
        );
    }
    Ok(())
}

fn implementer_brief() -> loom_core::kit::Brief {
    loom_core::kit::Brief {
        story: None,
        design_path: None,
        plan_path: None,
        role: Role::Implementer,
        ..cases::refiner_brief("d.md", "p.md")
    }
}

type Remote = tempfile::TempDir;

/// A clean repo whose branch is pushed to a bare remote.
fn pushed() -> Result<(tempfile::TempDir, Remote), Box<dyn std::error::Error>> {
    let remote = tempfile::tempdir()?;
    cases::git(remote.path(), &["init", "-q", "--bare"])?;
    let dir = cases::refined("d.md", "p.md")?;
    let url = remote.path().display().to_string();
    cases::git(dir.path(), &["remote", "add", "origin", &url])?;
    cases::git(dir.path(), &["push", "-q", "-u", "origin", "HEAD"])?;
    Ok((dir, remote))
}

// AC: TU-05.1
#[test]
fn a_missing_commit_is_a_git_error_not_an_absent_document() -> TestResult {
    let dir = cases::refined("d.md", "p.md")?;
    let kept = capture(dir.path(), CAPS);
    // Refs to commits that are not in Loom's repository.
    let forged = CapturedView::new(
        kept.repo.clone(),
        loom::inspect::RunRefs {
            head: "1".repeat(40),
            snapshot: "2".repeat(40),
        },
        kept.capture.clone(),
        CAPS,
    );
    for rev in [Rev::Head, Rev::Snapshot] {
        assert!(
            matches!(forged.blob_at(rev, "d.md"), Err(CheckError::Git(_))),
            "{rev:?}"
        );
    }
    // Listings and the export of missing commits are git errors too, not "too large".
    assert!(
        matches!(forged.dirty_paths(), Err(CheckError::Git(_))),
        "a listing of missing commits"
    );
    let exported = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(forged.with_plan_tree());
    assert!(
        matches!(&exported, Err(CheckError::Git(_))),
        "an export of a missing commit"
    );
    // A missing file of a real commit is still just absent, and a folder is no document.
    assert_eq!(kept.view.blob_at(Rev::Head, "nope.md")?, None);
    assert_eq!(kept.view.blob_at(Rev::Head, "")?, None);
    assert_eq!(kept.refs.head, kept.view.head()?);
    Ok(())
}

/// Writes `input` to `git --git-dir <repo> <args>`; its trimmed stdout.
fn git_dir_in(repo: &Path, args: &[&str], input: &[u8]) -> String {
    use std::io::Write as _;
    let mut child = Command::new("git")
        .arg("--git-dir")
        .arg(repo)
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

/// A commit in the repository `repo` on `parent`, whose tree is `parent`'s plus `bomb/`: one
/// subtree nested 20 times on each of 10 levels, a few KiB that list as 20^10 paths.
fn bomb_commit(repo: &Path, parent: &str) -> String {
    let mut entry = (
        "100644",
        "blob",
        git_dir_in(repo, &["hash-object", "-w", "--stdin"], b"x"),
    );
    for _ in 0..10 {
        let mut listing = String::new();
        for i in 0..20 {
            listing.push_str(
                &[
                    entry.0,
                    " ",
                    entry.1,
                    " ",
                    &entry.2,
                    "\tn",
                    &i.to_string(),
                    "\n",
                ]
                .concat(),
            );
        }
        entry = (
            "040000",
            "tree",
            git_dir_in(repo, &["mktree"], listing.as_bytes()),
        );
    }
    let top = git_dir_in(repo, &["ls-tree", parent], b"");
    let listing = [&top, "\n040000 tree ", &entry.2, "\tbomb\n"].concat();
    let tree = git_dir_in(repo, &["mktree"], listing.as_bytes());
    git_dir_in(
        repo,
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "commit-tree",
            "-p",
            parent,
            "-m",
            "bomb",
            &tree,
        ],
        b"",
    )
}

// H5: the captured view lists the run's trees bounded before it diffs them: a snapshot that is a
// tree bomb is `TooLarge` (the run fails its check), not a hang.
// AC: TU-05.1
#[test]
fn a_snapshot_that_is_a_tree_bomb_is_too_large_to_check() -> TestResult {
    let dir = cases::refined("d.md", "p.md")?;
    let kept = capture(dir.path(), CAPS);
    let bomb = bomb_commit(kept.repo.path(), &kept.refs.head);
    let view = CapturedView::new(
        kept.repo.clone(),
        loom::inspect::RunRefs {
            head: kept.refs.head.clone(),
            snapshot: bomb,
        },
        kept.capture.clone(),
        CAPS,
    );
    let started = std::time::Instant::now();

    let dirty = view.dirty_paths();
    let added = view.added_paths(&kept.base);

    assert!(
        matches!(&dirty, Err(CheckError::TooLarge(why)) if why.contains("more than")),
        "{dirty:?}"
    );
    assert!(matches!(&added, Err(CheckError::TooLarge(_))), "{added:?}");
    assert!(
        started.elapsed() < std::time::Duration::from_secs(60),
        "{:?}",
        started.elapsed()
    );
    Ok(())
}

/// A commit in the repository `repo` on `parent`, whose tree is `parent`'s plus one file whose path is
/// nearly as long as git and the file system take (4096 bytes), in folders with long names.
#[cfg(unix)]
fn long_path_commit(repo: &Path, parent: &str) -> String {
    let name = "n".repeat(255);
    let mut entry = "100644 blob ".to_owned();
    entry += &git_dir_in(repo, &["hash-object", "-w", "--stdin"], b"x");
    for _ in 0..15 {
        let listing = format!("{entry}\t{name}\n");
        entry = "040000 tree ".to_owned();
        entry += &git_dir_in(repo, &["mktree"], listing.as_bytes());
    }
    let top = git_dir_in(repo, &["ls-tree", parent], b"");
    // 16 names and the slashes between them: 4095 bytes.
    let listing = format!("{top}\n{entry}\t{name}\n");
    let tree = git_dir_in(repo, &["mktree"], listing.as_bytes());
    let who = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
    let commit = ["commit-tree", "-p", parent, "-m", "long", &tree];
    git_dir_in(repo, &[who.as_slice(), &commit].concat(), b"")
}

// What the slicer committed can't be written out on this machine, now or later: that is a finding, and
// not a fault that holds the planning repo back for ever.
// AC: TU-05.4, TU-05.6
#[cfg(unix)]
#[test]
fn a_snapshot_with_a_path_too_long_to_write_fails_the_slicer_s_check() -> TestResult {
    let dir = cases::planning_copy()?;
    let kept = capture(dir.path(), CAPS);
    let view = CapturedView::new(
        kept.repo.clone(),
        loom::inspect::RunRefs {
            head: kept.refs.head.clone(),
            snapshot: long_path_commit(kept.repo.path(), &kept.refs.head),
        },
        kept.capture.clone(),
        CAPS,
    );

    let view = run_async(view.with_plan_tree())?;

    let why = view
        .plan_tree()?
        .map(drop)
        .expect_err("it can't be written");
    assert!(why.contains("can't be written as a file"), "{why}");
    let brief = cases::slicer_brief(dir.path());
    let report = check::run_view(Role::Slicer, &brief, &view, None)?;
    assert!(
        matches!(report.failures.as_slice(), [one] if one.what == why),
        "{report:?}"
    );
    Ok(())
}

// A folder is no document, and a log that is over its cap is an error that names it: the check never
// takes the part it could read for the whole.
// AC: TU-05.1
#[test]
fn a_folder_is_no_document_and_a_log_over_its_cap_is_an_error() -> TestResult {
    let dir = cases::refined("docs/d.md", "docs/p.md")?;
    let entry = loom_run::dispatch::Entry::now(
        Role::Implementer,
        loom_run::dispatch::Template::TaskReviewer,
        true,
    )?;
    loom_run::dispatch::append(dir.path(), &entry)?;
    let name = "dispatches.jsonl";
    let whole = capture(dir.path(), CAPS);
    assert_eq!(whole.view.blob_at(Rev::Head, "docs")?, None);
    let text = whole.view.log_bytes(name)?;
    assert!(text.ends_with(b"\n"), "{text:?}");

    // `loom kit capture` cuts what it copies, but it ran in the worker's sandbox.
    let strict = ViewCaps {
        max_log_bytes: 8,
        ..CAPS
    };
    let (repo, refs) = (whole.repo.clone(), whole.refs.clone());
    let over = CapturedView::new(repo, refs, whole.capture.clone(), strict).log_bytes(name);
    assert!(
        matches!(&over, Err(CheckError::Log { name: of, .. }) if of == name),
        "{over:?}"
    );
    Ok(())
}
