//! Reading directive files: the numbered, named items of ordered lists.
//!
//! Only the front matter can fail here. Whether names are present and unique, or whether a mark
//! is allowed, is for the check rules to judge from the data.

use super::body::Sections;
use super::front_matter::split_front_matter;
use super::items::{Item, walk};
use crate::finding::Finding;
use crate::model::{Directive, DirectiveFile, DirectiveKind, DocFront};

/// Reads a directive file.
///
/// With `default_kind` every top-level ordered-list item of the body is a directive of that kind.
/// With `None` (`project.md`) the `## Engineering` and `## Design` sections set the kind and
/// lists elsewhere are not directives.
///
/// # Errors
/// A `parse` or `unknown-key` [`Finding`] for the front matter.
pub fn parse_directives(
    path: &str,
    text: &str,
    default_kind: Option<DirectiveKind>,
) -> Result<DirectiveFile, Finding> {
    let front = DocFront::parse(path, text)?;
    let split = split_front_matter(text);
    let mut directives = Vec::new();
    if let Some(kind) = default_kind {
        collect(split.body, split.body_line, kind, &mut directives);
    } else {
        let sections = Sections::parse(split.body, split.body_line);
        for (heading, section) in sections.iter() {
            let kind = if heading.eq_ignore_ascii_case("Engineering") {
                DirectiveKind::Engineering
            } else if heading.eq_ignore_ascii_case("Design") {
                DirectiveKind::Design
            } else {
                continue;
            };
            collect(&section.text, section.line, kind, &mut directives);
        }
    }
    Ok(DirectiveFile {
        path: path.to_owned(),
        front,
        directives,
    })
}

/// Adds the directives of every top-level ordered list in `text`.
fn collect(text: &str, first_line: u32, kind: DirectiveKind, out: &mut Vec<Directive>) {
    for list in walk(text, first_line)
        .lists
        .into_iter()
        .filter(|l| l.ordered)
    {
        out.extend(list.items.into_iter().map(|item| directive(item, kind)));
    }
}

/// A `Contradicts:` name as a directive name is read: without markup or a trailing full stop.
fn clean_name(raw: &str) -> &str {
    let markup = ['*', '_', '`'];
    raw.trim()
        .trim_end_matches('.')
        .trim_matches(markup)
        .trim_end_matches('.')
        .trim()
}

/// The text after a `Contradicts:` label on a line of an item's plain text, where emphasis and
/// strong delimiters and the list marker are already gone. The label is matched in any case: it
/// is a label, not a name. The name after it is matched exactly (decision 0023).
fn after_label(line: &str) -> Option<&str> {
    let (label, rest) = line.trim_start().split_at_checked("Contradicts:".len())?;
    label.eq_ignore_ascii_case("Contradicts:").then_some(rest)
}

/// The name of the first `Contradicts:` mark of an item, or `None` without a mark.
///
/// The name is the rest of the label's line, or, when that is empty, the next non-empty line. A
/// mark with no name at all gives `Some("")`, so the check rules can report it, not drop it.
fn contradicts_mark(plain: &str) -> Option<String> {
    let mut lines = plain.lines();
    while let Some(line) = lines.next() {
        let Some(rest) = after_label(line) else {
            continue;
        };
        let name = clean_name(rest);
        if !name.is_empty() {
            return Some(name.to_owned());
        }
        let next = lines.map(clean_name).find(|l| !l.is_empty());
        return Some(next.unwrap_or_default().to_owned());
    }
    None
}

/// How often the plain text says `Contradicts:`, in any case, wherever it stands.
fn mentions(plain: &str) -> usize {
    plain.to_ascii_lowercase().matches("contradicts:").count()
}

fn directive(item: Item, kind: DirectiveKind) -> Directive {
    let contradicts = contradicts_mark(&item.plain);
    let stray_mark = mentions(&item.plain) > usize::from(contradicts.is_some());
    Directive {
        name: item.name,
        kind,
        text: item.text,
        contradicts,
        stray_mark,
        line: item.line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), String>;

    fn read(path: &str, text: &str, kind: Option<DirectiveKind>) -> Result<DirectiveFile, String> {
        parse_directives(path, text, kind).map_err(|f| f.message)
    }

    const ENG: &str = "---\nstatus: draft\n---\n\n# Engineering\n\n1. **Quality over speed.** Take the time.\n2. **Small modules.** One job each.\n   Contradicts: Quality over speed\n3. No name here.\n";

    #[test]
    fn directive_names_drop_the_trailing_stop() -> TestResult {
        let f = read("d.md", ENG, Some(DirectiveKind::Engineering))?;
        assert!(f.front.is_some());
        assert_eq!(f.directives.len(), 3);
        assert_eq!(f.directives[0].name.as_deref(), Some("Quality over speed"));
        assert_eq!(f.directives[0].kind, DirectiveKind::Engineering);
        assert_eq!(f.directives[0].line, 7);
        assert_eq!(f.directives[1].name.as_deref(), Some("Small modules"));
        Ok(())
    }

    #[test]
    fn contradicts_line_is_read() -> TestResult {
        let f = read("d.md", ENG, Some(DirectiveKind::Design))?;
        assert_eq!(f.directives[0].contradicts, None);
        assert_eq!(
            f.directives[1].contradicts.as_deref(),
            Some("Quality over speed")
        );
        assert_eq!(f.directives[1].kind, DirectiveKind::Design);
        Ok(())
    }

    #[test]
    fn contradicts_name_drops_markup_and_stops() -> TestResult {
        for line in [
            "**Quality over speed**",
            "**Quality over speed.**",
            "`Quality over speed`.",
        ] {
            let text = format!("1. **Fast.** Go.\n   Contradicts: {line}\n");
            let f = read("d.md", &text, Some(DirectiveKind::Design))?;
            assert_eq!(
                f.directives[0].contradicts.as_deref(),
                Some("Quality over speed")
            );
        }
        Ok(())
    }

    fn contradicts_of(line: &str) -> Result<Option<String>, String> {
        let text = format!(
            "1. **Fast.** Go.
   {line}
"
        );
        let f = read("d.md", &text, Some(DirectiveKind::Design))?;
        Ok(f.directives[0].contradicts.clone())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_label_bold_label() -> TestResult {
        assert_eq!(
            contradicts_of("**Contradicts:** Quality over speed")?.as_deref(),
            Some("Quality over speed")
        );
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_label_italic_whole_line() -> TestResult {
        assert_eq!(
            contradicts_of("*Contradicts: Quality over speed*")?.as_deref(),
            Some("Quality over speed")
        );
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_label_underscore_label() -> TestResult {
        assert_eq!(
            contradicts_of("_Contradicts:_ Quality over speed")?.as_deref(),
            Some("Quality over speed")
        );
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_label_after_dash_marker() -> TestResult {
        assert_eq!(
            contradicts_of("- Contradicts: Quality over speed")?.as_deref(),
            Some("Quality over speed")
        );
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_label_after_star_marker() -> TestResult {
        assert_eq!(
            contradicts_of("* **Contradicts:** Quality over speed")?.as_deref(),
            Some("Quality over speed")
        );
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_label_lowercase_label() -> TestResult {
        assert_eq!(
            contradicts_of("contradicts: Quality over speed")?.as_deref(),
            Some("Quality over speed")
        );
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_label_uppercase_label() -> TestResult {
        assert_eq!(
            contradicts_of("CONTRADICTS: Quality over speed")?.as_deref(),
            Some("Quality over speed")
        );
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_label_bold_with_colon_outside() -> TestResult {
        assert_eq!(
            contradicts_of("**Contradicts**: Quality over speed")?.as_deref(),
            Some("Quality over speed")
        );
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_label_underscore_with_colon_outside() -> TestResult {
        assert_eq!(
            contradicts_of("__Contradicts__: Quality over speed")?.as_deref(),
            Some("Quality over speed")
        );
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_name_on_the_next_line_is_read() -> TestResult {
        let text = "1. **Big modules.** Put a feature in one file.
   Contradicts:
   Small modules
";
        let f = read("d.md", text, Some(DirectiveKind::Design))?;
        assert_eq!(
            f.directives[0].contradicts.as_deref(),
            Some("Small modules")
        );
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_label_without_a_name_is_kept_empty() -> TestResult {
        assert_eq!(contradicts_of("Contradicts:")?.as_deref(), Some(""));
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_name_is_still_matched_exactly() -> TestResult {
        assert_eq!(
            contradicts_of("**Contradicts:** quality over speed")?.as_deref(),
            Some("quality over speed")
        );
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_on_the_line_of_the_bold_name_is_read() -> TestResult {
        let text = "1. **Plain.** Contradicts: Small modules
";
        let f = read("d.md", text, Some(DirectiveKind::Design))?;
        assert_eq!(
            f.directives[0].contradicts.as_deref(),
            Some("Small modules")
        );
        assert_eq!(f.directives[0].name.as_deref(), Some("Plain"));
        assert!(!f.directives[0].stray_mark);
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_in_a_code_block_is_not_a_mark() -> TestResult {
        let text = "1. **Plain.** Text.

   ```
   Contradicts: Nothing here
   ```
";
        let f = read("d.md", text, Some(DirectiveKind::Design))?;
        assert_eq!(f.directives[0].contradicts, None);
        assert!(!f.directives[0].stray_mark);
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn contradicts_in_the_middle_of_a_sentence_is_a_stray_mark() -> TestResult {
        let text = "1. **Plain.** This idea Contradicts: Small modules a bit.
";
        let f = read("d.md", text, Some(DirectiveKind::Design))?;
        assert_eq!(f.directives[0].contradicts, None);
        assert!(f.directives[0].stray_mark);
        Ok(())
    }

    // AC: TU-01.3
    #[test]
    fn a_mark_that_was_read_is_not_a_stray_mark() -> TestResult {
        let f = read("d.md", ENG, Some(DirectiveKind::Design))?;
        assert!(f.directives.iter().all(|d| !d.stray_mark));
        Ok(())
    }

    #[test]
    fn project_headings_set_directive_kind() -> TestResult {
        let text = "# Project\n\nIntro:\n\n1. not a directive\n\n## Engineering\n\n### Group\n\n1. **A.** a\n\n## Design\n\n1. **B.** b\n\n## Other\n\n1. **C.** c\n";
        let f = read("project.md", text, None)?;
        let got: Vec<(Option<&str>, DirectiveKind)> = f
            .directives
            .iter()
            .map(|d| (d.name.as_deref(), d.kind))
            .collect();
        assert_eq!(
            got,
            [
                (Some("A"), DirectiveKind::Engineering),
                (Some("B"), DirectiveKind::Design)
            ]
        );
        Ok(())
    }

    #[test]
    fn unnamed_directive_has_no_name() -> TestResult {
        let f = read("d.md", ENG, Some(DirectiveKind::Engineering))?;
        assert_eq!(f.directives[2].name, None);
        assert!(f.directives[2].text.starts_with("No name here"));
        Ok(())
    }

    #[test]
    fn bad_front_matter_is_a_finding() {
        let r = read("d.md", "---\nstatus: final\n---\n1. **A.** a\n", None);
        assert!(r.is_err());
    }

    #[test]
    fn crlf_body_reads_like_lf() -> TestResult {
        let crlf = ENG.replace('\n', "\r\n");
        let a = read("d.md", ENG, Some(DirectiveKind::Engineering))?;
        let b = read("d.md", &crlf, Some(DirectiveKind::Engineering))?;
        assert_eq!(a.directives, b.directives);
        assert_eq!(b.directives.len(), 3);
        Ok(())
    }
}
