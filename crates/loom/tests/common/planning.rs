//! A planning repo for the poller's tests: a bare remote seeded with the fixture, Jann's clone
//! to change it, and the data directory the poller clones into.
//!
//! A binary includes this file with `#[path = "common/planning.rs"] mod planning;` and uses all
//! of it (see `common/mod.rs` on why).

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;

use crate::common::{BRANCH, TestError, git, posix};

/// The epic of the fixture.
pub const EPIC: &str = "components/web/initiative-shop/tickets/epic-cart/epic-cart.md";
/// The stories of the epic, `SH-2`, `SH-3` and `SH-4`.
pub const ADD: &str = "components/web/initiative-shop/tickets/epic-cart/tickets/story-add.md";
pub const REMOVE: &str = "components/web/initiative-shop/tickets/epic-cart/tickets/story-remove.md";
pub const CLEAR: &str = "components/web/initiative-shop/tickets/epic-cart/tickets/story-clear.md";
/// The backlog story `SH-5`.
pub const WISHLIST: &str = "components/web/backlog/story-wishlist.md";
/// The epic's folder.
pub const EPIC_DIR: &str = "components/web/initiative-shop/tickets/epic-cart";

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

fn identify(repo: &Path, name: &str) -> Result<(), TestError> {
    git(repo, &["config", "user.name", name])?;
    git(
        repo,
        &["config", "user.email", &format!("{name}@example.test")],
    )?;
    git(repo, &["config", "commit.gpgsign", "false"])?;
    git(repo, &["config", "core.autocrlf", "false"])?;
    Ok(())
}

/// The remote, Jann's clone and a data directory.
pub struct Planning {
    _tmp: TempDir,
    remote: PathBuf,
    jann: PathBuf,
    data: PathBuf,
}

impl Planning {
    /// A bare remote with the fixture on `main`.
    pub fn new() -> Result<Planning, TestError> {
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
        let jann = tmp.path().join("jann");
        git(
            tmp.path(),
            &[
                "clone",
                "-q",
                "-c",
                "core.autocrlf=false",
                &posix(&remote),
                &posix(&jann),
            ],
        )?;
        identify(&jann, "jann")?;
        let data = tmp.path().join("data");
        Ok(Planning {
            _tmp: tmp,
            remote,
            jann,
            data,
        })
    }

    /// The remote, as git takes it.
    pub fn remote(&self) -> String {
        posix(&self.remote)
    }

    /// The data directory the poller's clone goes under.
    pub fn data(&self) -> &Path {
        &self.data
    }

    /// The text of a file in Jann's clone.
    pub fn read(&self, path: &str) -> Result<String, TestError> {
        Ok(fs::read_to_string(self.jann.join(path))?)
    }

    /// Writes a file in Jann's clone.
    pub fn write(&self, path: &str, text: &str) -> Result<(), TestError> {
        let target = self.jann.join(path);
        fs::create_dir_all(target.parent().ok_or("no parent")?)?;
        fs::write(target, text)?;
        Ok(())
    }

    /// Removes a file in Jann's clone.
    pub fn remove(&self, path: &str) -> Result<(), TestError> {
        fs::remove_file(self.jann.join(path))?;
        Ok(())
    }

    /// Commits what changed in Jann's clone, pushes it and returns the commit.
    pub fn push(&self, message: &str) -> Result<String, TestError> {
        git(&self.jann, &["add", "-A"])?;
        git(&self.jann, &["commit", "-q", "-m", message])?;
        git(&self.jann, &["push", "-q", "origin", BRANCH])?;
        git(&self.jann, &["rev-parse", "HEAD"])
    }
}
