//! Keys for sliced stories (spec §4.2 R-m): every story file without a `key` gets the next free
//! key of its epic's prefix and `origin: sliced`, inserted as two lines at the end of its front
//! matter. Nothing else in the file changes.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::index::{Index, StoryHome};
use crate::model::Key;
use crate::parse::front_matter::split_front_matter;
use crate::read::{self, ReadError};
use crate::repo::Initiative;

/// One story that got a key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assigned {
    /// Repo-relative path of the story file.
    pub path: String,
    /// The key written into it.
    pub key: String,
}

/// Why keys could not be assigned.
#[derive(Debug, thiserror::Error)]
pub enum KeysError {
    /// The planning repo could not be read.
    #[error("cannot read the planning repo: {0}")]
    Read(#[from] ReadError),
    /// The epic the assignment is scoped to is not in the planning repo.
    #[error("the epic {0} is not in the planning repo")]
    EpicNotFound(String),
    /// A new story sits in an epic that has no key, so there is no prefix to number from.
    #[error("the epic {epic} has no `key`, so its new stories cannot get one")]
    EpicWithoutKey {
        /// The epic's folder name.
        epic: String,
    },
    /// An epic's key has a number too large to count from.
    #[error("the epic {epic} has the key {key}, whose number cannot be counted from")]
    BadEpicKey {
        /// The epic's folder name.
        epic: String,
        /// Its key.
        key: String,
    },
    /// A story file could not be read or written.
    #[error("cannot update {path}: {source}")]
    Io {
        /// The file.
        path: PathBuf,
        /// The cause.
        source: std::io::Error,
    },
    /// A story file has no closed front matter block to insert into.
    #[error("{0} has no front matter to put the key into")]
    NoFrontMatter(String),
}

/// Splits `ED-12` into its prefix and number.
fn split_key(key: &Key) -> Option<(String, u64)> {
    let text = key.to_string();
    let (prefix, number) = text.rsplit_once('-')?;
    Some((prefix.to_owned(), number.parse().ok()?))
}

/// Gives every new story (a story file without `key`) the next key of its epic's prefix.
///
/// The next number is one above the highest number of any key with that prefix in the whole
/// project (epics and stories), counting the keys given earlier in this call; stories are taken in
/// build order. Each file gets `key: <KEY>` and `origin: sliced` as the last two lines of its front
/// matter. Nothing is written when a new story's epic has no key.
///
/// With `epic` (the epic's repo-relative path, as in the brief) only the new stories of that epic
/// are given keys; other epics are not looked at, whatever state they are in. The highest number
/// is still taken across the whole project. `None` takes every new story of the repo.
///
/// # Errors
/// [`KeysError`] when the repo cannot be read, `epic` is not in it, a new story's epic has no key,
/// or a file cannot be edited.
pub fn assign(repo_root: &Path, epic: Option<&str>) -> Result<Vec<Assigned>, KeysError> {
    let repo = read::read(repo_root)?;
    let index = Index::build(&repo);
    if let Some(wanted) = epic {
        let known = repo
            .components
            .iter()
            .any(|c| c.initiative.as_ref().is_some_and(|i| has_epic(i, wanted)));
        if !known {
            return Err(KeysError::EpicNotFound(wanted.to_owned()));
        }
    }
    let mut highest: BTreeMap<String, u64> = BTreeMap::new();
    for key in index.keys.keys() {
        if let Some((prefix, number)) = split_key(key) {
            let top = highest.entry(prefix).or_insert(0);
            *top = (*top).max(number);
        }
    }
    let epic_scope = epic;
    let mut plan: Vec<Assigned> = Vec::new();
    for at in &index.stories {
        let story = at.story;
        let Some(file) = &story.file else { continue };
        if story.key().is_some() || story.is_dropped() {
            continue;
        }
        let StoryHome::Epic(_, epic) = at.home else {
            if epic_scope.is_some() {
                continue;
            }
            tracing::warn!(path = %file.path, "new story outside an epic: no prefix to take a key from");
            continue;
        };
        if epic_scope.is_some_and(|wanted| epic.path != wanted) {
            continue;
        }
        let epic_key = epic.key().ok_or_else(|| KeysError::EpicWithoutKey {
            epic: epic.slug.clone(),
        })?;
        let Some((prefix, _)) = split_key(epic_key) else {
            return Err(KeysError::BadEpicKey {
                epic: epic.slug.clone(),
                key: epic_key.to_string(),
            });
        };
        let top = highest.entry(prefix.clone()).or_insert(0);
        *top += 1;
        plan.push(Assigned {
            path: file.path.clone(),
            key: format!("{prefix}-{top}"),
        });
    }
    apply(repo_root, &plan)?;
    Ok(plan)
}

/// True when `initiative` or a child of it has the epic at `path`.
fn has_epic(initiative: &Initiative, path: &str) -> bool {
    initiative.epics.iter().any(|e| e.path == path)
        || initiative.children.iter().any(|c| has_epic(c, path))
}

/// Writes every assignment, or none: all new contents are computed (and the files validated)
/// before the first write, and a failing write puts the earlier files back.
fn apply(repo_root: &Path, plan: &[Assigned]) -> Result<(), KeysError> {
    let mut edits = Vec::with_capacity(plan.len());
    for item in plan {
        let path = repo_root.join(&item.path);
        let original = fs::read_to_string(&path).map_err(|source| KeysError::Io {
            path: path.clone(),
            source,
        })?;
        let updated = with_key_lines(&original, item)?;
        edits.push((path, original, updated));
    }
    for (done, (path, _, updated)) in edits.iter().enumerate() {
        if let Err(source) = fs::write(path, updated) {
            for (path, original, _) in &edits[..done] {
                if let Err(err) = fs::write(path, original) {
                    tracing::error!(path = %path.display(), %err, "cannot restore after a failed write");
                }
            }
            return Err(KeysError::Io {
                path: path.clone(),
                source,
            });
        }
    }
    Ok(())
}

/// The file's text with the two lines before the closing fence of its front matter, in the
/// file's own line ending.
fn with_key_lines(original: &str, item: &Assigned) -> Result<String, KeysError> {
    // The split looks past a BOM; so do the offsets below.
    let text = original.strip_prefix('\u{feff}').unwrap_or(original);
    let bom = &original[..original.len() - text.len()];
    let split = split_front_matter(text);
    if split.front.is_none() {
        return Err(KeysError::NoFrontMatter(item.path.clone()));
    }
    // The closing fence is the line just before the body.
    let body_start = text.len() - split.body.len();
    let before_body = text[..body_start].trim_end_matches(['\r', '\n']);
    let fence_start = before_body.rfind('\n').map_or(0, |i| i + 1);
    let eol = if text[..fence_start].ends_with("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let lines = format!("key: {}{eol}origin: sliced{eol}", item.key);
    Ok([bom, &text[..fence_start], &lines, &text[fence_start..]].concat())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    // AC: TU-04.2
    #[test]
    fn a_failing_file_leaves_the_earlier_ones_unchanged() -> TestResult {
        let dir = tempfile::tempdir()?;
        let good = "---\nid: 1\n---\n\nbody\n";
        fs::write(dir.path().join("a.md"), good)?;
        fs::write(dir.path().join("b.md"), "no front matter\n")?;
        let item = |path: &str, key: &str| Assigned {
            path: path.to_owned(),
            key: key.to_owned(),
        };
        let err = apply(dir.path(), &[item("a.md", "ED-1"), item("b.md", "ED-2")])
            .err()
            .ok_or("apply must fail")?;
        assert!(matches!(err, KeysError::NoFrontMatter(p) if p == "b.md"));
        assert_eq!(fs::read_to_string(dir.path().join("a.md"))?, good);
        Ok(())
    }
}
