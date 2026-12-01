//! The AC tag scan (R4, ruling R-i): `AC: <id>[, <id>…]` comments after `//` or `#`.
//!
//! The tag is Loom's own one-line format, so a regular expression is its parser.

use std::sync::LazyLock;

use regex::Regex;

use crate::text::as_text;

/// A criterion id: a story's key and number (`ED-12.3`) or an epic's key and requirement line
/// (`ED-4.R2`).
const ID: &str = r"[A-Z][A-Z0-9]*-[0-9]+\.R?[0-9]+";

/// A whole line that is a tag; group 1 is the list of ids.
static TAG: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!(r"^\s*(?://|#)\s*AC:\s*({ID}(?:\s*,\s*{ID})*)\s*$")).ok());

/// An `AC:` tag found in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    /// The repo-relative path of the file.
    pub path: String,
    /// The tag's line, from 1.
    pub line: u32,
    /// The criterion ids it names, in order.
    pub ids: Vec<String>,
}

/// The tags in `content`, the file `path`. A binary or non-UTF-8 file has none; `\r\n` line ends
/// read like `\n`.
#[must_use]
pub fn scan_tags(path: &str, content: &[u8]) -> Vec<Tag> {
    let Some(text) = as_text(content) else {
        return Vec::new();
    };
    let Some(tag) = TAG.as_ref() else {
        tracing::error!("the AC tag expression does not compile");
        return Vec::new();
    };
    text.lines()
        .enumerate()
        .filter_map(|(index, line)| {
            let list = tag.captures(line)?.get(1)?.as_str();
            Some(Tag {
                path: path.to_owned(),
                line: u32::try_from(index + 1).unwrap_or(u32::MAX),
                ids: list.split(',').map(|id| id.trim().to_owned()).collect(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::TAG;

    #[test]
    fn the_tag_expression_compiles() {
        assert!(TAG.is_some());
    }
}
