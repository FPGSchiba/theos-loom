//! Keys for sliced stories (spec §4.2 R-m): every story file without a `key` gets the next free
//! key of its epic's prefix and `origin: sliced`, inserted as two lines at the end of its front
//! matter. Nothing else in the file changes.

use std::collections::{BTreeMap, BTreeSet};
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
    /// A new story already has an `origin` other than `sliced`; it is not overwritten.
    #[error("{path} has `origin: {origin}`, not `sliced`: it is not overwritten")]
    OriginConflict {
        /// The file.
        path: String,
        /// The value it has.
        origin: String,
    },
    /// The front matter of a new story cannot be read to see whether it has an `origin`.
    #[error("the front matter of {path} cannot be read: {reason}")]
    FrontMatterUnreadable {
        /// The file.
        path: String,
        /// The cause.
        reason: String,
    },
}

/// The one front-matter key the insertion looks at.
#[derive(serde::Deserialize)]
struct OriginOnly {
    origin: Option<serde_json::Value>,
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
/// Here "new" means every keyless story that is not dropped. A caller that knows better which
/// story files are the slicer's (the Stop hook, with the set the slicer check requires keys on:
/// new, in the brief's epic, not dropped) calls [`assign_only`] instead.
///
/// # Errors
/// [`KeysError`] when the repo cannot be read, `epic` is not in it, a new story's epic has no key,
/// or a file cannot be edited.
pub fn assign(repo_root: &Path, epic: Option<&str>) -> Result<Vec<Assigned>, KeysError> {
    assign_among(repo_root, epic, None)
}

/// Like [`assign`], but only the keyless stories whose file is in `only` are given keys: a keyless
/// story outside it (a draft the seed already held) is left untouched, with no key and no origin.
/// The caller decides the set (for the slicer: new, in its epic, not dropped); dropped stories and
/// stories outside `epic` are skipped here as well. The
/// paths are relative to `repo_root` with `/` separators, as in [`Assigned::path`]. Numbering still
/// counts the whole project.
///
/// # Errors
/// As [`assign`].
pub fn assign_only(
    repo_root: &Path,
    epic: Option<&str>,
    only: &BTreeSet<String>,
) -> Result<Vec<Assigned>, KeysError> {
    assign_among(repo_root, epic, Some(only))
}

fn assign_among(
    repo_root: &Path,
    epic: Option<&str>,
    only: Option<&BTreeSet<String>>,
) -> Result<Vec<Assigned>, KeysError> {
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
        if only.is_some_and(|set| !set.contains(&file.path)) {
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

/// The file's text with `key:` (and `origin: sliced`, unless the file already says so) before the
/// closing fence of its front matter, in the file's own line ending. Another `origin` is an error.
fn with_key_lines(original: &str, item: &Assigned) -> Result<String, KeysError> {
    // The split looks past a BOM; so do the offsets below.
    let text = original.strip_prefix('\u{feff}').unwrap_or(original);
    let bom = &original[..original.len() - text.len()];
    let split = split_front_matter(text);
    let Some(block) = split.front else {
        return Err(KeysError::NoFrontMatter(item.path.clone()));
    };
    let parsed: OriginOnly =
        serde_saphyr::from_str(block.text).map_err(|err| KeysError::FrontMatterUnreadable {
            path: item.path.clone(),
            reason: err.to_string(),
        })?;
    let origin_line = match parsed.origin {
        None => true,
        Some(serde_json::Value::String(s)) if s == "sliced" => false,
        Some(other) => {
            return Err(KeysError::OriginConflict {
                path: item.path.clone(),
                origin: other
                    .as_str()
                    .map_or_else(|| other.to_string(), str::to_owned),
            });
        }
    };
    // The closing fence is the line just before the body.
    let body_start = text.len() - split.body.len();
    let before_body = text[..body_start].trim_end_matches(['\r', '\n']);
    let fence_start = before_body.rfind('\n').map_or(0, |i| i + 1);
    let eol = if text[..fence_start].ends_with("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines = format!("key: {}{eol}", item.key);
    if origin_line {
        lines.push_str("origin: sliced");
        lines.push_str(eol);
    }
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

    // AC: TU-04.2
    #[test]
    fn another_origin_is_an_error_and_nothing_is_written() -> TestResult {
        let dir = tempfile::tempdir()?;
        let good = "---
id: 1
---

body
";
        let other = "---
id: 2
origin: manual
---

body
";
        fs::write(dir.path().join("a.md"), good)?;
        fs::write(dir.path().join("b.md"), other)?;
        let item = |path: &str, key: &str| Assigned {
            path: path.to_owned(),
            key: key.to_owned(),
        };
        let err = apply(dir.path(), &[item("a.md", "ED-1"), item("b.md", "ED-2")])
            .err()
            .ok_or("apply must fail")?;
        assert!(
            matches!(&err, KeysError::OriginConflict { path, origin } if path == "b.md" && origin == "manual"),
            "{err}"
        );
        assert_eq!(fs::read_to_string(dir.path().join("a.md"))?, good);
        assert_eq!(fs::read_to_string(dir.path().join("b.md"))?, other);
        Ok(())
    }
}
