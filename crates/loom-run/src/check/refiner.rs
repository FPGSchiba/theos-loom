//! The refiner's check (R-k): the design and plan are committed, and the plan quotes every
//! criterion of the brief verbatim.
//!
//! Plan and `<id> <text>` are compared after the same normalisation: CRLF to LF, trailing
//! whitespace and leading indentation of every line dropped. A multi-line criterion must therefore
//! match as a block of lines, however the plan indents it. The block must also start at the start
//! of a line and end at the end of one; only a list or quote marker (`- `, `* `, `+ `, `> `,
//! `1. `) may stand in front of its first line.
//!
//! The design also holds the section `## Decisions during refinement` (R-l), with at least as many
//! list entries as the decider answered questions: the count, not the wording ([`decisions`]).
//! It also holds a non-empty `## What exists` section (decision 0048, [`what_exists`]).

use loom_core::kit::Brief;

use super::{CheckError, Document, Failure, RepoView, Report, Rev, document, safe_path};
use crate::decider_log::LogEntry;

mod decisions;
mod section;
mod what_exists;

/// The file name of the ask-decider log the refiner's questions are counted in.
const ASK_LOG: &str = "ask-decider.jsonl";

pub(super) fn check(
    brief: &Brief,
    view: &dyn RepoView,
    answered: Option<usize>,
) -> Result<Report, CheckError> {
    let story = brief
        .story
        .as_ref()
        .ok_or(CheckError::MissingField { field: "story" })?;
    let design = brief
        .design_path
        .as_deref()
        .ok_or(CheckError::MissingField {
            field: "design_path",
        })?;
    let plan = brief
        .plan_path
        .as_deref()
        .ok_or(CheckError::MissingField { field: "plan_path" })?;
    // Both paths are validated before either is looked at.
    safe_path::relative(design)?;
    safe_path::relative(plan)?;

    let mut report = Report::default();
    let design_text = read(view, "design", design, &mut report)?;
    let plan_text = read(view, "plan", plan, &mut report)?;
    if let Some(text) = design_text {
        let answered = match answered {
            Some(count) => count,
            None => view
                .log::<LogEntry>(ASK_LOG)?
                .iter()
                .filter(|entry| entry.is_answered_question())
                .count(),
        };
        let findings = [
            decisions::finding(&text, answered),
            what_exists::finding(&text),
        ];
        report
            .failures
            .extend(findings.into_iter().flatten().map(Failure::new));
    }
    if let Some(text) = plan_text {
        let text: Vec<String> = normalise(&text).lines().map(str::to_owned).collect();
        for criterion in &story.criteria {
            let wanted = normalise(&format!("{} {}", criterion.id, criterion.text));
            if !quotes(&text, &wanted) {
                report.failures.push(Failure::new(format!(
                    "plan lacks {} verbatim",
                    criterion.id
                )));
            }
        }
    }
    Ok(report)
}

/// The text of the document `rel` in the snapshot, with the findings about it added to `report`:
/// missing, over the cap, or not committed (its blob at head is not the one in the snapshot).
/// `None` when there is no text to read.
fn read(
    view: &dyn RepoView,
    name: &str,
    rel: &str,
    report: &mut Report,
) -> Result<Option<String>, CheckError> {
    let bytes = match document(view, Rev::Snapshot, rel)? {
        Document::Missing => {
            report
                .failures
                .push(Failure::new(format!("{name} missing: {rel}")));
            return Ok(None);
        }
        Document::TooBig(why) => {
            report.failures.push(Failure::new(format!("{name} {why}")));
            return Ok(None);
        }
        Document::Bytes(bytes) => bytes,
    };
    let committed = matches!(
        document(view, Rev::Head, rel)?,
        Document::Bytes(at_head) if at_head == bytes
    );
    if !committed {
        report
            .failures
            .push(Failure::new(format!("{name} not committed: {rel}")));
    }
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|e| CheckError::Io {
            what: format!("cannot read {rel}"),
            source: std::io::Error::new(std::io::ErrorKind::InvalidData, e),
        })
}

/// True when `wanted` (normalised, one or more lines) is a whole-line block of `text`, its first
/// line possibly behind a list or quote marker.
fn quotes(text: &[String], wanted: &str) -> bool {
    let wanted: Vec<&str> = wanted.lines().collect();
    let Some((first, rest)) = wanted.split_first() else {
        return true;
    };
    text.windows(wanted.len()).any(|block| {
        strip_marker(&block[0]) == *first && block[1..].iter().zip(rest).all(|(a, b)| a == b)
    })
}

/// The line without a leading list or quote marker.
fn strip_marker(line: &str) -> &str {
    for marker in ["- ", "* ", "+ ", "> "] {
        if let Some(rest) = line.strip_prefix(marker) {
            return rest.trim_start();
        }
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits > 0
        && let Some(rest) = line[digits..].strip_prefix(". ")
    {
        return rest.trim_start();
    }
    line
}

fn normalise(text: &str) -> String {
    text.lines().map(str::trim).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::{normalise, quotes};

    #[test]
    fn normalise_ignores_line_ends_and_indentation() {
        assert_eq!(normalise("a  \r\n    b\r\n"), normalise("a\nb"));
        assert_ne!(normalise("a b"), normalise("a\nb"));
    }

    fn lines(text: &str) -> Vec<String> {
        normalise(text).lines().map(str::to_owned).collect()
    }

    // AC: TU-04.6
    #[test]
    fn a_criterion_is_a_whole_line_block() {
        let text = lines("# Plan\n- ED-12.1 Then the total is the sum\n2. ED-12.2 a\n  b\n");
        assert!(quotes(&text, "ED-12.1 Then the total is the sum"));
        assert!(quotes(&text, "ED-12.2 a\nb"));
        assert!(!quotes(&text, "ED-12.1 Then the total"));
        assert!(!quotes(&text, "D-12.1 Then the total is the sum"));
        assert!(!quotes(&text, "ED-12.2 a\nb c"));
    }
}
