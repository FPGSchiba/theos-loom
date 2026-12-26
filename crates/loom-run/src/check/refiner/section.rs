//! The text of one level 2 section of a markdown design, found with `pulldown-cmark` so that code
//! fences and other levels of heading are told right.

use pulldown_cmark::{Event, HeadingLevel, Parser, Tag, TagEnd};

/// The text between the level 2 heading `heading` (for example `## What exists`) and the next
/// level 2 heading or the end of `design`; `None` when the design has no such heading.
pub(super) fn body<'a>(design: &'a str, heading: &str) -> Option<&'a str> {
    let title = heading.trim_start_matches('#').trim();
    // The text of the level 2 heading being read, if any.
    let mut reading: Option<String> = None;
    let mut start = None;
    for (event, range) in Parser::new(design).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading {
                level: HeadingLevel::H2,
                ..
            }) => {
                if let Some(start) = start {
                    return design.get(start..range.start);
                }
                reading = Some(String::new());
            }
            Event::Text(text) | Event::Code(text) => {
                if let Some(reading) = reading.as_mut() {
                    reading.push_str(&text);
                }
            }
            Event::End(TagEnd::Heading(HeadingLevel::H2))
                if reading.take().is_some_and(|text| text.trim() == title) =>
            {
                start = Some(range.end);
            }
            _ => {}
        }
    }
    start.and_then(|start| design.get(start..))
}

#[cfg(test)]
mod tests {
    use super::body;

    #[test]
    fn finds_the_text_up_to_the_next_h2() {
        let design = "# D\n\n## A\n\nfoo\n\n### B\nbar\n\n## C\nbaz\n";
        assert_eq!(
            body(design, "## A").map(str::trim),
            Some("foo\n\n### B\nbar")
        );
        assert_eq!(body(design, "## C").map(str::trim), Some("baz"));
        assert_eq!(body(design, "## B"), None);
    }

    #[test]
    fn a_heading_in_a_code_fence_is_not_one() {
        assert_eq!(body("```\n## A\n```\n", "## A"), None);
    }
}
