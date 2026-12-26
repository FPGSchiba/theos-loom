//! The opening phrase of the five templates, read from the kit.
//!
//! A template file holds the prompt the controller fills in, inside the first fenced block whose
//! fence starts in column 0 (the prompt's own fences are indented). The controller keeps a
//! template's opening sentence but condenses the prose after it, so a template is told by its
//! opening phrase alone, derived from the kit's copy at run time so that a re-copied superpowers
//! keeps working, or fails loudly (decision 0039):
//!
//! 1. Take the first non-empty line under the block's `prompt: |` line (the text sent as the
//!    tool's `prompt`; the `description:`, `model:` and `Subagent (...)` lines above it are never
//!    sent), trimmed. Only the builder check's block has no `prompt: |` line: it is the prompt
//!    itself. Any other template without one is an error.
//! 2. Cut it at the first `:`, `.`, `,` or `;`, at the first word with a `[` (a placeholder the
//!    controller replaces) and at the first word that is a single upper-case letter (the `N` of
//!    "Task N"). Trim the rest.
//!
//! A phrase of fewer than `MIN_WORDS` (3) words is an error, and so are two templates whose
//! phrases are equal or one holds the other (compared normalised, see [`normalise`]): the
//! templates could not be told apart.

use std::path::{Path, PathBuf};
use std::{fs, io};

use thiserror::Error;

use super::Template;

/// An opening phrase has at least this many words.
const MIN_WORDS: usize = 3;

/// The templates and where each lives in the kit.
const FILES: [(Template, &str); 5] = [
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
    (
        Template::BuilderCheck,
        "vendor/superpowers/skills/brainstorming/builder-check-prompt.md",
    ),
];

/// The opening phrases could not be read from the kit.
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
    /// A template has no fenced prompt block, or no text under its `prompt: |` line.
    #[error("template {0} has no fenced prompt block with an opening line")]
    NoPrompt(PathBuf),
    /// A template's opening phrase has fewer than three words.
    #[error("the opening phrase {phrase:?} of template {path} has fewer than {MIN_WORDS} words")]
    TooShort {
        /// The template file.
        path: PathBuf,
        /// The phrase, as derived.
        phrase: String,
    },
    /// Two templates' opening phrases are equal or one holds the other.
    #[error("the opening phrases {first:?} and {second:?} of two templates overlap")]
    Overlap {
        /// One phrase.
        first: String,
        /// The other phrase.
        second: String,
    },
}

/// The opening phrase of each template, normalised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Openings {
    by_template: Vec<(Template, String)>,
}

impl Openings {
    /// Reads the templates from the kit directory `kit` and derives their opening phrases.
    ///
    /// # Errors
    ///
    /// When a template is missing, has no fenced prompt block, has a phrase of fewer than three
    /// words, or when two phrases are equal or one holds the other.
    pub fn from_kit(kit: &Path) -> Result<Self, DispatchError> {
        let mut by_template: Vec<(Template, String)> = Vec::with_capacity(FILES.len());
        for (template, relative) in FILES {
            let path = kit.join(relative);
            let text = fs::read_to_string(&path).map_err(|source| DispatchError::Read {
                path: path.clone(),
                source,
            })?;
            let bare = template == Template::BuilderCheck;
            let phrase = normalise(
                &opening_phrase(&text, bare)
                    .ok_or_else(|| DispatchError::NoPrompt(path.clone()))?,
            );
            if phrase.split(' ').filter(|w| !w.is_empty()).count() < MIN_WORDS {
                return Err(DispatchError::TooShort { path, phrase });
            }
            if let Some((_, other)) = by_template
                .iter()
                .find(|(_, other)| other.contains(&phrase) || phrase.contains(other.as_str()))
            {
                return Err(DispatchError::Overlap {
                    first: other.clone(),
                    second: phrase,
                });
            }
            by_template.push((template, phrase));
        }
        Ok(Self { by_template })
    }

    /// The normalised opening phrase of `template`; none for [`Template::Other`].
    #[must_use]
    pub fn of(&self, template: Template) -> Option<&str> {
        self.by_template
            .iter()
            .find(|(t, _)| *t == template)
            .map(|(_, phrase)| phrase.as_str())
    }
}

/// Lower-cases `text` and turns every run of whitespace, line breaks included, into one space.
pub(super) fn normalise(text: &str) -> String {
    text.to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Steps 1 and 2 of the rule; `None` when the file has no fenced block, the block has no
/// `prompt: |` line and `bare` (the builder check's block, which is the prompt itself) is not set,
/// or the block has no non-empty line under it.
pub(super) fn opening_phrase(text: &str, bare: bool) -> Option<String> {
    let mut lines = text.lines();
    lines.find(|line| line.trim_end() == "```")?;
    let block: Vec<&str> = lines.take_while(|line| line.trim_end() != "```").collect();
    let start = match block.iter().position(|line| line.trim() == "prompt: |") {
        Some(at) => at + 1,
        None if bare => 0,
        None => return None,
    };
    let first = block[start..]
        .iter()
        .map(|line| line.trim())
        .find(|line| !line.is_empty())?;
    let cut = first
        .find([':', '.', ',', ';'])
        .map_or(first, |at| &first[..at]);
    let words: Vec<&str> = cut
        .split_whitespace()
        .take_while(|word| !word.contains('[') && !is_single_capital(word))
        .collect();
    Some(words.join(" "))
}

/// Whether the word is one upper-case letter.
fn is_single_capital(word: &str) -> bool {
    let mut chars = word.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if c.is_uppercase())
}
