//! Design and plan path patterns: the `spec_path` / `plan_path` of a `component.toml`.
//!
//! A pattern is a repo-relative path with the placeholders `{key}`, `{slug}` and `{story}`
//! (`{key}-{slug}`). Custom code, not a crate: three fixed placeholders need no template engine.

use thiserror::Error;

/// Where a story's design (spec) lives when `spec_path` is not set.
pub const DEFAULT_SPEC_PATH: &str = "docs/specs/stories/{story}.md";

/// Where a story's plan lives when `plan_path` is not set.
pub const DEFAULT_PLAN_PATH: &str = "docs/plans/{story}.md";

/// Why a path pattern cannot be expanded.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PathPatternError {
    /// A `{name}` that is not `key`, `slug` or `story`.
    #[error("unknown placeholder `{{{0}}}`: use `{{key}}`, `{{slug}}` or `{{story}}`")]
    UnknownPlaceholder(String),
    /// A `{` without its `}`.
    #[error("unclosed `{{` in the path pattern")]
    UnclosedBrace,
    /// The result is an absolute path.
    #[error("the path pattern gives an absolute path; it must be relative to the repo")]
    Absolute,
    /// The result has a `..` component.
    #[error("the path pattern gives a path with a `..` component")]
    ParentComponent,
}

/// Expands `pattern` for the story `key` and `slug`.
///
/// # Errors
/// An unknown placeholder, an unclosed `{`, or a result that is absolute or has a `..` component.
pub fn expand(pattern: &str, key: &str, slug: &str) -> Result<String, PathPatternError> {
    let mut out = String::with_capacity(pattern.len());
    let mut rest = pattern;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let close = after.find('}').ok_or(PathPatternError::UnclosedBrace)?;
        match &after[..close] {
            "key" => out.push_str(key),
            "slug" => out.push_str(slug),
            "story" => {
                out.push_str(key);
                out.push('-');
                out.push_str(slug);
            }
            other => return Err(PathPatternError::UnknownPlaceholder(other.to_owned())),
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    if is_absolute(&out) {
        return Err(PathPatternError::Absolute);
    }
    if out.split(['/', '\\']).any(|part| part == "..") {
        return Err(PathPatternError::ParentComponent);
    }
    Ok(out)
}

/// Absolute on every platform: a leading slash or backslash, or a drive prefix.
fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with(['/', '\\'])
        || std::path::Path::new(path).is_absolute()
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':')
}

/// The slug of a story file stem: the stem without its `story-`, `spike-` or `bug-` prefix.
#[must_use]
pub fn slug_of(stem: &str) -> &str {
    ["story-", "spike-", "bug-"]
        .iter()
        .find_map(|prefix| stem.strip_prefix(prefix))
        .unwrap_or(stem)
}
