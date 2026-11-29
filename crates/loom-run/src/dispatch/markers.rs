//! The marker lines of the four templates, read from the kit.
//!
//! A template file holds the prompt the controller fills in, inside the first fenced block whose
//! fence starts in column 0 (the prompt's own fences are indented). The rule that picks the
//! markers of a template, applied to the kit's copy at run time so that a re-copied superpowers
//! keeps working, or fails loudly:
//!
//! 1. Take the lines under that block's `prompt: |` line (the text sent as the tool's `prompt`;
//!    the `description:`, `model:` and `Subagent (...)` lines above it are never sent), trimmed.
//! 2. Drop a line with a `[`...`]` placeholder (the controller replaces it), a line shorter
//!    than `MIN_LEN` (30) characters, and a list item or heading (a line starting with `-`, `*`,
//!    `#` or a digit): generic text that any controller prompt may repeat.
//! 3. Drop a line that is also a candidate of another of the four templates.
//! 4. The first `MARKER_COUNT` (2) lines left are the template's markers.
//!
//! A template with no marker left is an error: it cannot be told from the others.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::{fs, io};

use thiserror::Error;

use super::Template;

/// A marker line is at least this many characters long.
const MIN_LEN: usize = 30;
/// A template gets at most this many marker lines.
const MARKER_COUNT: usize = 2;

/// The four templates and where each lives in the kit.
const FILES: [(Template, &str); 4] = [
    (
        Template::TaskImplementer,
        "vendor/superpowers/skills/subagent-driven-development/implementer-prompt.md",
    ),
    (
        Template::TaskReviewer,
        "vendor/superpowers/skills/subagent-driven-development/task-reviewer-prompt.md",
    ),
    (
        Template::ReReview,
        "vendor/superpowers/skills/subagent-driven-development/re-review-prompt.md",
    ),
    (
        Template::FinalReviewer,
        "vendor/superpowers/skills/requesting-code-review/code-reviewer.md",
    ),
];

/// The markers could not be read from the kit.
#[derive(Debug, Error)]
pub enum DispatchError {
    /// A template file is missing or unreadable.
    #[error("cannot read template {path}: {source}")]
    Read {
        /// The template file.
        path: PathBuf,
        /// The operating system's error.
        #[source]
        source: io::Error,
    },
    /// A template has no fenced prompt block.
    #[error("template {0} has no fenced prompt block")]
    NoPrompt(PathBuf),
    /// No line of a template is distinct from the other three.
    #[error("no marker line of template {0} is distinct from the other templates")]
    NoMarker(PathBuf),
}

/// The marker lines of the four templates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Markers {
    by_template: Vec<(Template, Vec<String>)>,
}

impl Markers {
    /// Reads the four templates from the kit directory `kit` and picks their markers.
    ///
    /// # Errors
    ///
    /// When a template is missing, has no fenced prompt block, or has no distinct marker.
    pub fn from_kit(kit: &Path) -> Result<Self, DispatchError> {
        let mut candidates = Vec::with_capacity(FILES.len());
        for (template, relative) in FILES {
            let path = kit.join(relative);
            let text = fs::read_to_string(&path).map_err(|source| DispatchError::Read {
                path: path.clone(),
                source,
            })?;
            let lines =
                candidate_lines(&text).ok_or_else(|| DispatchError::NoPrompt(path.clone()))?;
            candidates.push((template, path, lines));
        }
        let mut by_template = Vec::with_capacity(candidates.len());
        for (template, path, lines) in &candidates {
            let others: HashSet<&String> = candidates
                .iter()
                .filter(|(other, ..)| other != template)
                .flat_map(|(.., lines)| lines)
                .collect();
            let markers: Vec<String> = lines
                .iter()
                .filter(|line| !others.contains(line))
                .take(MARKER_COUNT)
                .cloned()
                .collect();
            if markers.is_empty() {
                return Err(DispatchError::NoMarker(path.clone()));
            }
            by_template.push((*template, markers));
        }
        Ok(Self { by_template })
    }

    /// The markers of `template`; none for [`Template::Other`].
    #[must_use]
    pub fn of(&self, template: Template) -> &[String] {
        self.by_template
            .iter()
            .find(|(t, _)| *t == template)
            .map_or(&[], |(_, markers)| markers)
    }
}

/// Steps 1 and 2 of the rule; `None` when the file has no fenced block with a `prompt: |` line.
fn candidate_lines(text: &str) -> Option<Vec<String>> {
    let mut lines = text.lines();
    lines.find(|line| line.trim_end() == "```")?;
    let mut block = lines.take_while(|line| line.trim_end() != "```");
    block.find(|line| line.trim() == "prompt: |")?;
    Some(
        block
            .map(str::trim)
            .filter(|line| {
                line.chars().count() >= MIN_LEN
                    && !has_placeholder(line)
                    && !line
                        .starts_with(|c: char| matches!(c, '-' | '*' | '#') || c.is_ascii_digit())
            })
            .map(str::to_owned)
            .collect(),
    )
}

/// Whether the line holds a `[...]` placeholder.
fn has_placeholder(line: &str) -> bool {
    line.find('[')
        .is_some_and(|open| line[open..].contains(']'))
}
