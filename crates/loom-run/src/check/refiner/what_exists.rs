//! The design's `## What exists` section (decision 0048): it must be there and say something.

use loom_core::kit::WHAT_EXISTS_HEADING;

use super::section;

/// What is wrong with the what-exists section of `design`, or `None` when it is right.
pub(super) fn finding(design: &str) -> Option<String> {
    match section::body(design, WHAT_EXISTS_HEADING) {
        None => Some(format!("design lacks the section `{WHAT_EXISTS_HEADING}`")),
        Some(body) if body.trim().is_empty() => {
            Some(format!("the section `{WHAT_EXISTS_HEADING}` is empty"))
        }
        Some(_) => None,
    }
}
