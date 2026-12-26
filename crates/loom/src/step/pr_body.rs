//! Puts Loom's section into a pull request's body (R-n). The body is the worker's text; the section
//! is Loom's, between two HTML comments that name the run. So a worker's own `## Loom` heading, or
//! a section it wrote itself, never stands in for Loom's, and a repeated finish replaces the section
//! instead of adding a second one. The whole stays within GitHub's limit.

use loom_core::run::RunId;

/// The most characters of a body: GitHub refuses more than 65536.
const MAX_BODY: usize = 65_000;
/// How much of the end of a body that must be cut stays: its trailers (P06's R8) are there.
const KEPT_END: usize = 2_000;
/// Closes Loom's section.
const END: &str = "<!-- /loom-section -->";

/// Opens the section of `run`.
fn begin(run: RunId) -> String {
    format!("<!-- loom-section run={run} -->")
}

/// `body` with `section` as Loom's section for `run`, at its end.
pub(super) fn complete(body: &str, run: RunId, section: &str) -> String {
    let begin = begin(run);
    let own = without(body, &begin);
    let block = format!("{begin}\n{}\n{END}\n", section.trim_end());
    let room = MAX_BODY.saturating_sub(block.chars().count() + 2);
    format!("{}\n\n{block}", cut(own.trim_end(), room))
}

/// `body` without what stands between `begin` and the end of a section; a `begin` that is never
/// closed goes alone.
fn without(body: &str, begin: &str) -> String {
    let mut rest = body.to_owned();
    while let Some(from) = rest.find(begin) {
        let after = from + begin.len();
        let to = rest[after..]
            .find(END)
            .map_or(after, |at| after + at + END.len());
        rest.replace_range(from..to, "");
    }
    rest
}

/// `text` in at most `room` characters: its middle goes when it is longer.
fn cut(text: &str, room: usize) -> String {
    const NOTE: &str = "\n\n[Loom cut the text here: GitHub's limit]\n\n";
    let count = text.chars().count();
    if count <= room {
        return text.to_owned();
    }
    let end = KEPT_END.min(room / 2);
    let start = room.saturating_sub(end + NOTE.chars().count());
    let head: String = text.chars().take(start).collect();
    let tail: String = text.chars().skip(count - end).collect();
    format!("{head}{NOTE}{tail}")
}

/// `text` on one line of at most `most` characters, as a list entry of the section: nothing in it can
/// close the section.
pub(super) fn one_line(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = line.replace("<!--", "&lt;!--");
    match line.char_indices().nth(most) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None => line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_s_own_loom_heading_is_not_taken_for_the_section() {
        let run = RunId::new();
        let body = "Builds it.\n\n## Loom\n\n- all is well\n\nLoom-Run: 1";
        let done = complete(body, run, "## Loom\n\n- Story: `S`\n");
        assert!(done.starts_with(body), "{done}");
        assert!(done.contains(&format!("run={run} -->\n## Loom\n\n- Story: `S`")));
        assert_eq!(done.matches("## Loom").count(), 2);
    }

    #[test]
    fn the_section_of_a_run_is_replaced_also_one_the_worker_wrote() {
        let run = RunId::new();
        let forged = format!("Text.\n\n{}\n## Loom\n- forged\n{END}\nMore.", begin(run));
        let once = complete(&forged, run, "## Loom\n- one\n");
        assert!(!once.contains("forged") && once.contains("More."), "{once}");
        let twice = complete(&once, run, "## Loom\n- two\n");
        assert!(
            !twice.contains("- one") && twice.contains("- two"),
            "{twice}"
        );
        assert_eq!(complete(&twice, run, "## Loom\n- two\n"), twice);
        // A marker that nothing closes takes no text with it.
        let open = format!("Text.\n{}\nLoom-Run: 1", begin(run));
        let done = complete(&open, run, "## Loom\n");
        assert!(done.contains("Loom-Run: 1"), "{done}");
        assert_eq!(done.matches("loom-section run=").count(), 1);
    }

    #[test]
    fn a_long_body_is_cut_in_its_middle_and_keeps_its_trailers() {
        let run = RunId::new();
        let body = format!(
            "Start.\n{}\n\nLoom-Story: S\nLoom-Run: 1",
            "\u{e4}".repeat(65_000)
        );
        let section = format!("## Loom\n{}", "x".repeat(5_000));
        let done = complete(&body, run, &section);
        assert!(done.chars().count() <= 65_536, "{}", done.chars().count());
        assert!(done.starts_with("Start.") && done.contains("GitHub's limit"));
        assert!(done.contains("Loom-Story: S\nLoom-Run: 1"));
        assert!(done.contains(&section) && done.ends_with(&format!("{END}\n")));
    }

    #[test]
    fn a_decision_is_one_line() {
        assert_eq!(one_line("a\n  b\tc", 100), "a b c");
    }

    #[test]
    fn an_entry_is_one_short_line_that_cannot_close_the_section() {
        assert_eq!(one_line("a\n  b\tc", 10), "a b c");
        assert_eq!(one_line("\u{e4}\u{e4}\u{e4}", 2), "\u{e4}\u{e4}...");
        assert!(!one_line(END, 100).contains("<!--"));
    }
}
