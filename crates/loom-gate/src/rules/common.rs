//! What the audit and the contract side of a rule judge the same way, written once.

use std::collections::BTreeSet;

use git_conventional::Commit;
use globset::{GlobBuilder, GlobMatcher};

use crate::repo::CommitInfo;
use crate::tags::Tag;

/// R4: one reason per id in `tags` that is not in `known`, naming the file, the line and the id.
pub(crate) fn unknown_tag_reasons(tags: &[Tag], known: &BTreeSet<String>) -> Vec<String> {
    tags.iter()
        .flat_map(|tag| tag.ids.iter().map(move |id| (tag, id)))
        .filter(|(_, id)| !known.contains(*id))
        .map(|(tag, id)| {
            format!(
                "{} line {}: the tag names `{id}`, which is no criterion of the project",
                tag.path, tag.line
            )
        })
        .collect()
}

/// R7: a `forbidden_paths` glob as the contract reads it (`*` stays in a folder, exact case).
///
/// # Errors
/// What is wrong with the glob.
pub(crate) fn forbidden_glob(glob: &str) -> Result<GlobMatcher, String> {
    GlobBuilder::new(glob)
        .literal_separator(true)
        .build()
        .map(|g| g.compile_matcher())
        .map_err(|error| error.kind().to_string())
}

/// R8: the reason `commit` is no Conventional Commit, naming it; `None` when it is one.
pub(crate) fn not_conventional(commit: &CommitInfo) -> Option<String> {
    let error = Commit::parse(&commit.message).err()?;
    let subject = commit.message.lines().next().unwrap_or_default();
    Some(format!(
        "commit {} \"{subject}\" is not a Conventional Commit: {error}",
        short(&commit.sha)
    ))
}

/// The first seven characters of a sha, as git shows it.
pub(crate) fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}
