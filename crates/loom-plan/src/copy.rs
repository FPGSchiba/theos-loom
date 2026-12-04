//! The planning copy (P05 R-i): which planning-repo files a worker role may read, and copying
//! them into a run's `plan` folder. Workers never hold a planning token; the driver copies.
//!
//! The slicer is not served here: it gets a writable clone of the whole repo.

use std::fs;
use std::path::{Component, Path, PathBuf};

use loom_core::kit::Role;
use thiserror::Error;

use crate::index::{Index, StoryHome};
use crate::repo::PlanningRepo;

/// The folder of design and canon files, relative to the planning repo.
const CANON_DIR: &str = "canon";

/// Why files cannot be selected or copied.
#[derive(Debug, Error)]
pub enum CopyError {
    /// No story, spike or bug has this key.
    #[error("no story has the key `{0}`")]
    UnknownItem(String),
    /// The role gets a clone, not a selection.
    #[error("the {0} role gets a clone of the planning repo, not a file selection")]
    UnsupportedRole(Role),
    /// The story has no pulled file, so there is nothing of it to copy.
    #[error("the story `{0}` has no file in the planning repo")]
    NoStoryFile(String),
    /// A symlink in the planning repo: copying it could reach files outside the repo.
    #[error("`{}` is a symlink; the planning copy refuses symlinks", .0.display())]
    Symlink(PathBuf),
    /// A path to copy is absolute or climbs out of the planning repo.
    #[error("the path `{}` is outside the planning repo", .0.display())]
    OutsideRoot(PathBuf),
    /// A file or folder could not be read or written.
    #[error("{}: {source}", path.display())]
    Io {
        /// The path involved.
        path: PathBuf,
        /// The cause.
        source: std::io::Error,
    },
}

/// The repo-relative files `role` may read for the story `key`, sorted, without duplicates.
///
/// The refiner reads the story, its plan file, its epic, the project and component directives,
/// the vision and everything under `canon/`; the implementer the story and the directives.
///
/// # Errors
/// An unknown key, the slicer role, or a `canon/` folder that cannot be read.
pub fn files_for(repo: &PlanningRepo, role: Role, key: &str) -> Result<Vec<PathBuf>, CopyError> {
    if role == Role::Slicer {
        return Err(CopyError::UnsupportedRole(role));
    }
    let index = Index::build(repo);
    let at = index
        .stories
        .iter()
        .find(|at| at.story.key().is_some_and(|k| k.to_string() == key))
        .ok_or_else(|| CopyError::UnknownItem(key.to_owned()))?;
    let story_file = at
        .story
        .file
        .as_ref()
        .ok_or_else(|| CopyError::NoStoryFile(key.to_owned()))?;
    let mut files: Vec<&str> = vec![story_file.path.as_str()];
    files.extend(repo.project_directives.iter().map(|d| d.path.as_str()));
    files.extend(at.component.engineering.iter().map(|d| d.path.as_str()));
    files.extend(at.component.design.iter().map(|d| d.path.as_str()));
    if role == Role::Refiner {
        files.extend(at.story.plan.iter().map(|p| p.path.as_str()));
        if let StoryHome::Epic(_, epic) = at.home {
            files.extend(epic.file.iter().map(|f| f.path.as_str()));
        }
        files.extend(repo.vision.iter().map(|v| v.document.path.as_str()));
    }
    let mut paths: Vec<PathBuf> = files.into_iter().map(PathBuf::from).collect();
    if role == Role::Refiner {
        walk(&repo.root, Path::new(CANON_DIR), &mut paths)?;
    }
    paths.sort();
    paths.dedup();
    Ok(paths)
}

/// Adds every file under `root/dir` to `out`, as paths relative to `root`. A missing folder adds
/// nothing.
fn walk(root: &Path, dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), CopyError> {
    let full = root.join(dir);
    refuse_symlink(&full)?;
    let entries = match fs::read_dir(&full) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(source) => return Err(CopyError::Io { path: full, source }),
    };
    for entry in entries {
        let entry = entry.map_err(|source| CopyError::Io {
            path: full.clone(),
            source,
        })?;
        let rel = dir.join(entry.file_name());
        let kind = entry.file_type().map_err(|source| CopyError::Io {
            path: root.join(&rel),
            source,
        })?;
        if kind.is_symlink() {
            return Err(CopyError::Symlink(root.join(&rel)));
        }
        if kind.is_dir() {
            walk(root, &rel, out)?;
        } else if kind.is_file() {
            out.push(rel);
        }
    }
    Ok(())
}

/// Copies exactly `files` (relative to `root`) into `dest`, keeping their relative paths.
///
/// # Errors
/// A path that is absolute or climbs out of `root`, or an I/O failure.
pub fn copy_into(root: &Path, files: &[PathBuf], dest: &Path) -> Result<(), CopyError> {
    if let Some(bad) = files
        .iter()
        .find(|f| !f.components().all(|c| matches!(c, Component::Normal(_))))
    {
        return Err(CopyError::OutsideRoot(bad.clone()));
    }
    for file in files {
        let target = dest.join(file);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|source| CopyError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let mut walked = root.to_path_buf();
        for part in file.components() {
            walked.push(part);
            refuse_symlink(&walked)?;
        }
        let from = root.join(file);
        fs::copy(&from, &target).map_err(|source| CopyError::Io { path: from, source })?;
    }
    Ok(())
}

/// Fails with [`CopyError::Symlink`] when `path` is a symlink; a missing path passes.
fn refuse_symlink(path: &Path) -> Result<(), CopyError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(CopyError::Symlink(path.to_path_buf())),
        _ => Ok(()),
    }
}
