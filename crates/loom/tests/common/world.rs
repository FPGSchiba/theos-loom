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

    /// The remote's `main` head.
    pub fn head(&self) -> Result<String, TestError> {
        git(&self.remote, &["rev-parse", BRANCH])
    }

    /// The text of `path` on the remote's `main`.
    pub fn show(&self, path: &str) -> Result<String, TestError> {
        git(&self.remote, &["show", &format!("{BRANCH}:{path}")])
    }

    /// Jann commits `files` (path to text; `None` deletes) and pushes.
    pub fn jann_pushes(&self, files: &[(&str, Option<&str>)]) -> Result<(), TestError> {
        git(&self.jann, &["pull", "-q", "--ff-only", "origin", BRANCH])?;
        for (path, text) in files {
            let target = self.jann.join(path);
            match text {
                Some(text) => {
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(target, text)?;
                }
                None => fs::remove_file(target)?,
            }
        }
        git(&self.jann, &["add", "-A"])?;
        git(&self.jann, &["commit", "-q", "-m", "docs: jann"])?;
        git(
            &self.jann,
            &["push", "-q", "origin", &format!("HEAD:{BRANCH}")],
        )?;
        Ok(())
    }

    /// The paths of the commits by `author` after `base` on the remote (`git log --name-only`).
    pub fn paths_since(&self, base: &str, author: &str) -> Result<Vec<String>, TestError> {
        let out = git(
            &self.remote,
            &[
                "log",
                "--name-only",
                "--format=",
                &format!("--author={author}"),
                &format!("{base}..{BRANCH}"),
            ],
        )?;
        Ok(out
            .lines()
            .filter(|l| !l.is_empty())
            .map(str::to_owned)
            .collect())
    }
}
