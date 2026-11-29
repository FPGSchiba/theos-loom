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
    /// A new story sits in an epic that has no key, so there is no prefix to number from.
    #[error("the epic {epic} has no `key`, so its new stories cannot get one")]
    EpicWithoutKey {
        /// The epic's folder name.
        epic: String,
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
/// # Errors
/// [`KeysError`] when the repo cannot be read, a new story's epic has no key, or a file cannot be
/// edited.
pub fn assign(repo_root: &Path) -> Result<Vec<Assigned>, KeysError> {
    let repo = read::read(repo_root)?;
    let index = Index::build(&repo);
    let mut highest: BTreeMap<String, u64> = BTreeMap::new();
    for key in index.keys.keys() {
        if let Some((prefix, number)) = split_key(key) {
            let top = highest.entry(prefix).or_insert(0);
            *top = (*top).max(number);
        }
    }
    let mut plan: Vec<Assigned> = Vec::new();
    for at in &index.stories {
        let story = at.story;
        let Some(file) = &story.file else { continue };
        if story.key().is_some() || story.is_dropped() {
            continue;
        }
        let StoryHome::Epic(_, epic) = at.home else {
            tracing::warn!(path = %file.path, "new story outside an epic: no prefix to take a key from");
            continue;
        };
        let epic_key = epic.key().ok_or_else(|| KeysError::EpicWithoutKey {
            epic: epic.slug.clone(),
        })?;
        let Some((prefix, _)) = split_key(epic_key) else {
            continue;
        };
        let top = highest.entry(prefix.clone()).or_insert(0);
        *top += 1;
        plan.push(Assigned {
            path: file.path.clone(),
            key: format!("{prefix}-{top}"),
        });
    }
    for item in &plan {
        insert_lines(repo_root, item)?;
    }
    Ok(plan)
}

/// Inserts the two lines before the closing fence of the file's front matter, in the file's own
/// line ending.
fn insert_lines(repo_root: &Path, item: &Assigned) -> Result<(), KeysError> {
    let path = repo_root.join(&item.path);
    let io = |source| KeysError::Io {
        path: path.clone(),
        source,
    };
    let original = fs::read_to_string(&path).map_err(io)?;
    // The split looks past a BOM; so do the offsets below.
    let text = original.strip_prefix('\u{feff}').unwrap_or(&original);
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
    let out = [bom, &text[..fence_start], &lines, &text[fence_start..]].concat();
    fs::write(&path, out).map_err(io)
}
