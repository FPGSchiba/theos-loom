//! What tests do with a [`World`]: read the remote and push as Jann.
//!
//! Apart from `world.rs`, so that a binary that only builds a `World` does not include methods it
//! never calls (see `mod.rs`).

use std::fs;

use crate::common::{BRANCH, TestError, git};
use crate::world::World;

impl World {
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
