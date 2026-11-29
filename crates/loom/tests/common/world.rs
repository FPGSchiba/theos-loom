//! The planning repo of a test: a bare remote, the sync's clone and Jann's clone.

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::common::{BRANCH, TestError, git, posix};

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// A local git identity, so that no test depends on the global one.
fn identify(repo: &Path, name: &str) -> Result<(), TestError> {
    git(repo, &["config", "user.name", name])?;
    git(
        repo,
        &["config", "user.email", &format!("{name}@example.test")],
    )?;
    git(repo, &["config", "commit.gpgsign", "false"])?;
    // No line-ending conversion, whatever the global config says.
    git(repo, &["config", "core.autocrlf", "false"])?;
    Ok(())
}

/// The planning repo of a test: the remote and the two clones, in one temp dir.
pub struct World {
    _tmp: TempDir,
    /// The bare remote.
    pub remote: PathBuf,
    /// The sync's clone.
    pub sync: PathBuf,
    /// Jann's clone.
    pub jann: PathBuf,
}

impl World {
    /// A bare remote with the fixture committed on `main`, and a clone each for the sync and Jann.
    pub fn new() -> Result<World, TestError> {
        let tmp = tempfile::tempdir()?;
        let seed = tmp.path().join("seed");
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/planning");
        copy_dir(&fixture, &seed)?;
        git(&seed, &["init", "-q", "-b", BRANCH])?;
        identify(&seed, "seed")?;
        git(&seed, &["add", "-A"])?;
        git(&seed, &["commit", "-q", "-m", "chore: the fixture"])?;
        let remote = tmp.path().join("remote.git");
        fs::create_dir_all(&remote)?;
        git(&remote, &["init", "-q", "--bare", "-b", BRANCH])?;
        git(
            &seed,
            &["push", "-q", &posix(&remote), &format!("HEAD:{BRANCH}")],
        )?;
        let sync = tmp.path().join("sync");
        let jann = tmp.path().join("jann");
        for (clone, name) in [(&sync, "loom"), (&jann, "jann")] {
            git(
                tmp.path(),
                &[
                    "clone",
                    "-q",
                    "-c",
                    "core.autocrlf=false",
                    &posix(&remote),
                    &posix(clone),
                ],
            )?;
            identify(clone, name)?;
        }
        Ok(World {
            _tmp: tmp,
            remote,
            sync,
            jann,
        })
    }
}
