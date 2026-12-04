//! The design's `## Decisions during refinement` section (spec R-l), read with `pulldown-cmark`
//! so that code fences, nested lists and other levels of heading are told right.

use loom_core::kit::DECISIONS_HEADING;
use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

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
    let title = DECISIONS_HEADING.trim_start_matches('#').trim();
    let mut found = false;
    let mut count = 0;
    let mut depth = 0_usize;
    // The text of the level 2 heading being read, if any.
    let mut heading: Option<String> = None;
    for event in Parser::new(design) {
        match event {
            Event::Start(Tag::Heading {
                level: HeadingLevel::H2,
                ..
            }) => {
                if found {
                    break;
                }
                heading = Some(String::new());
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some(heading) = heading.as_mut() {
                    heading.push_str(&text);
                }
            }
            Event::End(TagEnd::Heading(HeadingLevel::H2)) => {
                found = heading.take().is_some_and(|text| text.trim() == title);
            }
            Event::Start(Tag::List(_)) if found => depth += 1,
            Event::End(TagEnd::List(_)) if found => depth = depth.saturating_sub(1),
            Event::Start(Tag::Item) if found && depth == 1 => count += 1,
            _ => {}
        }
    }
    found.then_some(count)
}
