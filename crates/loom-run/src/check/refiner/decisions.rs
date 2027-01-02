//! The design's `## Decisions during refinement` section (spec R-l), read with `pulldown-cmark`
//! so that code fences, nested lists and other levels of heading are told right.

use loom_core::kit::DECISIONS_HEADING;
use pulldown_cmark::{Event, Parser, Tag, TagEnd};

use super::section;

/// What is wrong with the decisions section of `design` given `answered` answered questions, or
/// `None` when it is right.
pub(super) fn finding(design: &str, answered: usize) -> Option<String> {
    let Some(entries) = entries(design) else {
        return Some(format!("design lacks the section `{DECISIONS_HEADING}`"));
    };
    (entries < answered).then(|| {
        format!(
            "the decisions section lists {entries} entries but {answered} questions were answered"
        )
    })
}

/// The number of top-level list entries in the decisions section, up to the next `## ` heading;
/// `None` when the design has no such section.
fn entries(design: &str) -> Option<usize> {
    let body = section::body(design, DECISIONS_HEADING)?;
    let mut count = 0;
    let mut depth = 0_usize;
    for event in Parser::new(body) {
        match event {
            Event::Start(Tag::List(_)) => depth += 1,
            Event::End(TagEnd::List(_)) => depth = depth.saturating_sub(1),
            Event::Start(Tag::Item) if depth == 1 => count += 1,
            _ => {}
        }
    }
    Some(count)
}
