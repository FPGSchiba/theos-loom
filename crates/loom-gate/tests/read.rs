//! Reads of single files of a commit that may be a worker's or a PR's (spec P05 §10.10 H5): the
//! size is asked first, and a file over `MAX_READ_BYTES` is refused unread; R4's tag scan skips it.

use std::path::Path;
use std::process::Command;

use loom_gate::GateError;
use loom_gate::contract::head_tag_ids;
use loom_gate::repo::{Checkout, MAX_READ_BYTES};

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

/// A tag line, assembled so that this file's own text holds no tag.
fn tag(ids: &str) -> String {
    format!("// A{}: {ids}\n", "C")
}

#[tokio::test]
async fn a_file_over_the_read_cap_is_refused_unread_and_not_scanned_for_tags() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    git(dir, &["init", "-q", "-b", "main"])?;
    let mut big = vec![b'a'; usize::try_from(MAX_READ_BYTES)? + 1];
    big.extend_from_slice(tag("ED-1.2").as_bytes());
    std::fs::write(dir.join("big.rs"), &big)?;
    std::fs::write(dir.join("small.rs"), tag("ED-1.1"))?;
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "-q", "-m", "files"])?;
    let head = git(dir, &["rev-parse", "HEAD"])?;
    let checkout = Checkout::at(dir);

    let refused = checkout.read(&head, "big.rs").await;
    let small = checkout.read(&head, "small.rs").await?;
    let missing = checkout.read(&head, "none.rs").await?;
    let ids = head_tag_ids(&checkout, &head).await?;

    assert!(
        matches!(
            &refused,
            Err(GateError::FileTooLarge { path, size, cap })
                if path == "big.rs" && *size > *cap && *cap == MAX_READ_BYTES
        ),
        "{refused:?}"
    );
    assert_eq!(small, Some(tag("ED-1.1").into_bytes()));
    assert_eq!(missing, None);
    assert_eq!(
        ids.into_iter().collect::<Vec<_>>(),
        ["ED-1.1"],
        "the big file is skipped"
    );
    Ok(())
}
