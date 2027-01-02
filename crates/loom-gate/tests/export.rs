//! `Checkout::export_tree`: every tracked file, byte for byte, within its caps (spec P05 §10.10
//! H5): the sizes and the entry count are checked with `cat-file --batch-check` before anything
//! is written, and the blobs are streamed.

use std::fmt::Write as _;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use loom_gate::GateError;
use loom_gate::repo::{Checkout, ExportCaps};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn git(cwd: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
    let out = Command::new("git")
        .current_dir(cwd)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.test"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).into_owned().into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// A repository with `files` committed; returns it and the commit.
fn repo_with(dir: &Path, files: &[(&str, &[u8])]) -> Result<String, Box<dyn std::error::Error>> {
    git(dir, &["init", "-q", "-b", "main"])?;
    for (path, bytes) in files {
        let target = dir.join(path);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(target, bytes)?;
    }
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "-q", "-m", "files"])?;
    git(dir, &["rev-parse", "HEAD"])
}

const CAPS: ExportCaps = ExportCaps {
    max_bytes: 1 << 30,
    max_entries: 1000,
    time: Duration::from_secs(60),
};

#[tokio::test]
async fn an_export_writes_the_stored_bytes_whatever_the_attributes_say() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src)?;
    let big: Vec<u8> = (0..3 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    let commit = repo_with(
        &src,
        &[
            (".gitattributes", b"* text eol=crlf ident\n"),
            ("a/b.txt", b"$Id$\nline\n"),
            ("big.bin", &big),
            ("empty", b""),
        ],
    )?;
    let out = tmp.path().join("out");
    std::fs::create_dir_all(&out)?;

    Checkout::at(&src).export_tree(&commit, &out, CAPS).await?;

    assert_eq!(std::fs::read(out.join("a/b.txt"))?, b"$Id$\nline\n");
    assert_eq!(std::fs::read(out.join("big.bin"))?, big);
    assert_eq!(std::fs::read(out.join("empty"))?, b"");
    Ok(())
}

#[tokio::test]
async fn an_export_over_its_byte_cap_writes_nothing() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src)?;
    let commit = repo_with(&src, &[("a.txt", &[b'a'; 600]), ("b.txt", &[b'b'; 600])])?;
    let out = tmp.path().join("out");
    std::fs::create_dir_all(&out)?;
    let caps = ExportCaps {
        max_bytes: 1000,
        ..CAPS
    };

    let refused = Checkout::at(&src).export_tree(&commit, &out, caps).await;

    assert!(
        matches!(&refused, Err(GateError::TooLarge(why)) if why.contains("1200") && why.contains("1000")),
        "{refused:?}"
    );
    assert_eq!(std::fs::read_dir(&out)?.count(), 0, "nothing is written");
    Ok(())
}

#[tokio::test]
async fn an_export_over_its_entry_cap_writes_nothing() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src)?;
    let commit = repo_with(&src, &[("a", b"1"), ("b", b"2"), ("c", b"3")])?;
    let out = tmp.path().join("out");
    std::fs::create_dir_all(&out)?;
    let caps = ExportCaps {
        max_entries: 2,
        ..CAPS
    };

    let refused = Checkout::at(&src).export_tree(&commit, &out, caps).await;

    assert!(
        matches!(&refused, Err(GateError::TooLarge(why)) if why.contains("more than 2 files")),
        "{refused:?}"
    );
    assert_eq!(std::fs::read_dir(&out)?.count(), 0, "nothing is written");
    Ok(())
}

#[tokio::test]
async fn an_export_of_a_missing_commit_is_an_error() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src)?;
    repo_with(&src, &[("a", b"1")])?;
    let out = tmp.path().join("out");
    std::fs::create_dir_all(&out)?;

    let missing = Checkout::at(&src)
        .export_tree("0123456789012345678901234567890123456789", &out, CAPS)
        .await;

    assert!(matches!(missing, Err(GateError::Git(_))), "{missing:?}");
    Ok(())
}

/// Writes `input` to `git <args>` in `dir`; its trimmed stdout.
fn git_in(dir: &Path, args: &[&str], input: &[u8]) -> Result<String, Box<dyn std::error::Error>> {
    use std::io::Write as _;
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    child.stdin.take().ok_or("no stdin")?.write_all(input)?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err(format!("git {args:?} failed").into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// A commit in `dir` whose tree nests one subtree `width` times on each of `depth` levels: a few
/// KiB of objects that list as `width ^ depth` files.
fn tree_bomb(dir: &Path, width: usize, depth: usize) -> Result<String, Box<dyn std::error::Error>> {
    let blob = git_in(dir, &["hash-object", "-w", "--stdin"], b"x")?;
    let mut entry = ("100644", "blob", blob);
    for _ in 0..depth {
        let mut listing = String::new();
        for i in 0..width {
            writeln!(listing, "{} {} {}\tn{i}", entry.0, entry.1, entry.2)?;
        }
        let tree = git_in(dir, &["mktree"], listing.as_bytes())?;
        entry = ("040000", "tree", tree);
    }
    git(dir, &["commit-tree", "-m", "bomb", &entry.2])
}

// H5: the listing is cut off past the entry cap as it comes, so a tree bomb neither hangs nor
// fills memory.
#[tokio::test]
async fn a_tree_bomb_is_too_large_without_being_listed() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src)?;
    git(&src, &["init", "-q", "-b", "main"])?;
    let bomb = tree_bomb(&src, 20, 10)?;
    let out = tmp.path().join("out");
    std::fs::create_dir_all(&out)?;
    let started = std::time::Instant::now();

    let refused = Checkout::at(&src).export_tree(&bomb, &out, CAPS).await;

    assert!(
        matches!(&refused, Err(GateError::TooLarge(why)) if why.contains("more than 1000 files")),
        "{refused:?}"
    );
    assert!(
        started.elapsed() < Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(std::fs::read_dir(&out)?.count(), 0, "nothing is written");
    Ok(())
}

// A name git takes and the file system does not: the tree's own doing, told apart from a disk error.
// AC: TU-05.4
#[tokio::test]
async fn a_path_that_cannot_be_a_file_is_told_by_its_name() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src)?;
    repo_with(&src, &[("a", b"a")])?;
    let blob = git(&src, &["rev-parse", "HEAD:a"])?;
    let long = "n".repeat(300);
    for path in [long.clone(), format!("{long}/a")] {
        let entry = format!("100644,{blob},{path}");
        git(&src, &["read-tree", "HEAD"])?;
        git(&src, &["update-index", "--add", "--cacheinfo", &entry])?;
        let tree = git(&src, &["write-tree"])?;
        let out = tempfile::tempdir()?;

        let refused = Checkout::at(&src)
            .export_tree(&tree, out.path(), CAPS)
            .await;

        assert!(
            matches!(&refused, Err(GateError::BadPath { path: of }) if *of == path),
            "{refused:?}"
        );
    }
    Ok(())
}
