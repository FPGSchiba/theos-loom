//! Subagent dispatches in the implementer role (spec R-u).
//!
//! The controller of subagent-driven-development fills one of superpowers prompt templates
//! for every subagent it starts. [`classify`] tells which one a prompt was built from, by its
//! opening phrase, read from the kit's own copy of the templates ([`Openings`]); [`append`] and [`read`]
//! keep the log of every start, allowed or denied, which the stop check and the hook share.
//! The skills log ([`record_skill`], [`sdd_loaded`]) holds that the worker loaded the kit's
//! `subagent-driven-development`; before that every start is denied (decision 0040).
//! The [`answers`] of builder-check subagents go in the same log file (spec R-k).

pub mod answers;
mod log;
mod openings;
mod skills;

use serde::{Deserialize, Serialize};

pub use log::{Entry, append, entries, read};
pub(crate) use log::{git_dir, top_level};
pub use openings::{DispatchError, Openings};
pub use skills::{SDD_SKILL, SkillEntry, is_sdd, record as record_skill, sdd_loaded};

/// The template a subagent prompt was built from. The wire name is the kebab-case variant name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Template {
    /// `subagent-driven-development/implementer-prompt.md`.
    TaskImplementer,
    /// `subagent-driven-development/task-reviewer-prompt.md`.
    TaskReviewer,
    /// `subagent-driven-development/re-review-prompt.md`.
    ReReview,
    /// `requesting-code-review/code-reviewer.md`: the whole-branch final reviewer.
    FinalReviewer,
    /// `brainstorming/builder-check-prompt.md`: the refiner's fresh-subagent check of a design.
    BuilderCheck,
    /// A prompt that was built from none of the five.
    Other,
}

/// Tells which template `prompt` was built from.
///
/// A prompt matches a template when it holds the template's opening phrase. Both are normalised
/// first (lower case, every run of whitespace, line breaks included, one space), so the
/// controller's hard wraps, case and indentation do not matter. The final reviewer is checked
/// first, as it is the one the hook denies.
#[must_use]
pub fn classify(prompt: &str, openings: &Openings) -> Template {
    let prompt = openings::normalise(prompt);
    [
        Template::FinalReviewer,
        Template::TaskImplementer,
        Template::TaskReviewer,
        Template::ReReview,
        Template::BuilderCheck,
    ]
    .into_iter()
    .find(|&template| {
        openings
            .of(template)
            .is_some_and(|phrase| prompt.contains(phrase))
    })
    .unwrap_or(Template::Other)
}

#[cfg(test)]
mod tests;
