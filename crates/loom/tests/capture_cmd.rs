//! `loom kit capture` run as the built binary on temporary repositories.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use loom_run::capture::manifest::{LogState, Manifest};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn git_in(dir: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

struct Fixture {
    tmp: tempfile::TempDir,
    clone: PathBuf,
    out: PathBuf,
    base: String,
    head: String,
}

/// A clone on branch `story` with a commit over `base`, an uncommitted change, an untracked file
/// and an ignored file.
fn fixture() -> Result<Fixture, Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    let clone = tmp.path().join("work");
    fs::create_dir(&clone)?;
    git_in(&clone, &["init", "-q", "-b", "story"])?;
    fs::write(clone.join(".gitignore"), "ignored.txt\n")?;
    fs::write(clone.join("a.txt"), "one\n")?;
    git_in(&clone, &["add", "-A"])?;
    git_in(&clone, &["commit", "-q", "-m", "base"])?;
    let base = git_in(&clone, &["rev-parse", "HEAD"])?;
    fs::write(clone.join("b.txt"), "two\n")?;
    git_in(&clone, &["add", "-A"])?;
    git_in(&clone, &["commit", "-q", "-m", "work"])?;
    let head = git_in(&clone, &["rev-parse", "HEAD"])?;
    fs::write(clone.join("a.txt"), "changed\n")?;
    fs::write(clone.join("untracked.txt"), "new\n")?;
    fs::write(clone.join("ignored.txt"), "secret\n")?;
    let out = tmp.path().join("out");
    fs::create_dir(&out)?;
    Ok(Fixture {
        tmp,
        clone,
        out,
        base,
        head,
    })
}

fn capture(f: &Fixture, extra: &[&str]) -> Result<Output, Box<dyn std::error::Error>> {
    capture_in(&f.clone, f, extra)
}

fn capture_in(
    cwd: &Path,
    f: &Fixture,
    extra: &[&str],
) -> Result<Output, Box<dyn std::error::Error>> {
    Ok(Command::new(env!("CARGO_BIN_EXE_loom"))
        .current_dir(cwd)
        .args(["kit", "capture", "--out"])
        .arg(&f.out)
        .args(["--base", &f.base, "--branch", "story"])
        .args(["--run", "22222222-2222-2222-2222-222222222222"])
        .args(extra)
        .output()?)
}

fn succeeded(out: &Output) {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn manifest(f: &Fixture) -> Result<Manifest, Box<dyn std::error::Error>> {
    Ok(serde_json::from_slice(&fs::read(
        f.out.join("capture.json"),
    )?)?)
}

fn state_of(m: &Manifest, name: &str) -> Option<LogState> {
    m.logs.iter().find(|l| l.name == name).map(|l| l.state)
}

fn write_logs(f: &Fixture) -> TestResult {
    let dir = f.clone.join(".git/loom");
    fs::create_dir_all(&dir)?;
    for name in ["dispatches", "skills", "ask-decider"] {
        fs::write(
            dir.join(format!("{name}.jsonl")),
            format!("{{\"n\":\"{name}\"}}\n"),
        )?;
    }
    Ok(())
}

fn path_str(p: &Path) -> Result<&str, Box<dyn std::error::Error>> {
    Ok(p.to_str().ok_or("path is not UTF-8")?)
}

// AC: TU-05.1
#[test]
fn capture_writes_a_verifiable_bundle_a_snapshot_logs_and_a_manifest() -> TestResult {
    let f = fixture()?;
    write_logs(&f)?;
    let index_before = fs::read(f.clone.join(".git/index"))?;
    let status_before = git_in(&f.clone, &["status", "--porcelain"])?;
    let out = capture(&f, &[])?;
    succeeded(&out);

    // The bundle verifies in a fresh repository that holds the base.
    let fresh = f.tmp.path().join("fresh");
    fs::create_dir(&fresh)?;
    git_in(&fresh, &["init", "-q"])?;
    git_in(&fresh, &["fetch", "-q", path_str(&f.clone)?, &f.base])?;
    let bundle = f.out.join("run.bundle");
    git_in(&fresh, &["bundle", "verify", path_str(&bundle)?])?;
    git_in(
        &fresh,
        &[
            "fetch",
            "-q",
            path_str(&bundle)?,
            "refs/loom/head:refs/loom/head",
            "refs/loom/snapshot:refs/loom/snapshot",
        ],
    )?;
    assert_eq!(git_in(&fresh, &["rev-parse", "refs/loom/head"])?, f.head);
    let snapshot = git_in(&fresh, &["rev-parse", "refs/loom/snapshot"])?;
    assert_eq!(
        git_in(&fresh, &["rev-parse", "refs/loom/snapshot^"])?,
        f.head
    );
    let show = |path: &str| git_in(&fresh, &["show", &format!("refs/loom/snapshot:{path}")]);
    assert_eq!(show("a.txt")?, "changed");
    assert_eq!(show("untracked.txt")?, "new");
    assert_eq!(show("b.txt")?, "two");
    assert!(show("ignored.txt").is_err());

    // The clone is as it was.
    assert_eq!(git_in(&f.clone, &["rev-parse", "HEAD"])?, f.head);
    assert_eq!(fs::read(f.clone.join(".git/index"))?, index_before);
    assert_eq!(git_in(&f.clone, &["status", "--porcelain"])?, status_before);

    // The manifest names the three shas and the logs.
    let m = manifest(&f)?;
    assert_eq!(m.format, 1);
    assert_eq!(m.run.to_string(), "22222222-2222-2222-2222-222222222222");
    assert_eq!(m.base, f.base);
    assert_eq!(m.head, f.head);
    assert_eq!(m.snapshot, snapshot);
    for name in ["dispatches", "skills", "ask-decider"] {
        let file = format!("{name}.jsonl");
        assert_eq!(state_of(&m, &file), Some(LogState::Present), "{file}");
        assert_eq!(
            fs::read_to_string(f.out.join("logs").join(&file))?,
            format!("{{\"n\":\"{name}\"}}\n")
        );
    }
    Ok(())
}

#[test]
fn a_missing_log_is_absent() -> TestResult {
    let f = fixture()?;
    succeeded(&capture(&f, &[])?);
    let m = manifest(&f)?;
    assert_eq!(m.logs.len(), 3);
    assert!(m.logs.iter().all(|l| l.state == LogState::Absent));
    Ok(())
}

#[test]
fn a_log_over_the_cap_is_cut_at_the_last_full_line() -> TestResult {
    let f = fixture()?;
    write_logs(&f)?;
    fs::write(
        f.clone.join(".git/loom/skills.jsonl"),
        "{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n",
    )?;
    succeeded(&capture(&f, &["--max-log-bytes", "20"])?);
    let m = manifest(&f)?;
    assert_eq!(state_of(&m, "skills.jsonl"), Some(LogState::Cut));
    assert_eq!(
        fs::read_to_string(f.out.join("logs/skills.jsonl"))?,
        "{\"a\":1}\n{\"a\":2}\n"
    );
    assert_eq!(state_of(&m, "dispatches.jsonl"), Some(LogState::Present));
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_symlinked_or_fifo_log_is_absent_and_not_followed() -> TestResult {
    let f = fixture()?;
    write_logs(&f)?;
    let dir = f.clone.join(".git/loom");
    let secret = f.tmp.path().join("secret");
    fs::write(&secret, "do not copy\n")?;
    fs::remove_file(dir.join("dispatches.jsonl"))?;
    std::os::unix::fs::symlink(&secret, dir.join("dispatches.jsonl"))?;
    fs::remove_file(dir.join("skills.jsonl"))?;
    let made = Command::new("mkfifo")
        .arg(dir.join("skills.jsonl"))
        .status()?;
    assert!(made.success());
    succeeded(&capture(&f, &[])?);
    let m = manifest(&f)?;
    assert_eq!(state_of(&m, "dispatches.jsonl"), Some(LogState::Absent));
    assert_eq!(state_of(&m, "skills.jsonl"), Some(LogState::Absent));
    assert!(!f.out.join("logs/dispatches.jsonl").exists());
    assert!(!f.out.join("logs/skills.jsonl").exists());
    Ok(())
}

#[test]
fn a_base_that_is_not_an_ancestor_of_head_fails_with_a_reason() -> TestResult {
    let f = fixture()?;
    git_in(&f.clone, &["stash", "-q", "-u"])?;
    git_in(&f.clone, &["checkout", "-q", "--orphan", "other"])?;
    git_in(
        &f.clone,
        &["commit", "-q", "--allow-empty", "-m", "unrelated"],
    )?;
    let unrelated = git_in(&f.clone, &["rev-parse", "HEAD"])?;
    git_in(&f.clone, &["checkout", "-q", "story"])?;
    let f = Fixture {
        base: unrelated,
        ..f
    };
    let out = capture(&f, &[])?;
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("not an ancestor"), "{err}");
    assert!(!f.out.join("capture.json").exists());
    Ok(())
}

#[test]
fn a_head_that_is_not_the_branch_fails_with_a_reason() -> TestResult {
    let f = fixture()?;
    git_in(&f.clone, &["checkout", "-q", "-b", "elsewhere"])?;
    let out = capture(&f, &[])?;
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("elsewhere") && err.contains("story"), "{err}");
    Ok(())
}

#[test]
fn a_missing_run_id_is_refused() -> TestResult {
    let f = fixture()?;
    let out = Command::new(env!("CARGO_BIN_EXE_loom"))
        .current_dir(&f.clone)
        .args(["kit", "capture", "--out"])
        .arg(&f.out)
        .args(["--base", &f.base, "--branch", "story"])
        .output()?;
    assert!(!out.status.success());
    assert!(!f.out.join("capture.json").exists());
    Ok(())
}

#[test]
fn a_missing_clone_fails_with_a_reason() -> TestResult {
    let f = fixture()?;
    let empty = f.tmp.path().join("empty");
    fs::create_dir(&empty)?;
    let out = capture_in(&empty, &f, &[])?;
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("loom: capture:"));
    Ok(())
}

#[test]
fn a_base_that_looks_like_an_option_is_a_rev_that_is_not_there() -> TestResult {
    let f = fixture()?;
    let f = Fixture {
        base: "--all".to_owned(),
        ..f
    };
    let out = Command::new(env!("CARGO_BIN_EXE_loom"))
        .current_dir(&f.clone)
        .args(["kit", "capture", "--out"])
        .arg(&f.out)
        .arg(format!("--base={}", f.base))
        .args(["--branch", "story"])
        .args(["--run", "22222222-2222-2222-2222-222222222222"])
        .output()?;
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("the base commit is not in the clone"), "{err}");
    Ok(())
}

// Git shortens a branch's name to `heads/<name>` when a tag has the same: the branch is told by its
// whole name.
// AC: TU-05.1
#[test]
fn a_tag_named_as_the_branch_does_not_hide_that_head_is_on_it() -> TestResult {
    let f = fixture()?;
    git_in(&f.clone, &["tag", "story", &f.base])?;
    succeeded(&capture(&f, &[])?);
    Ok(())
}
