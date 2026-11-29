//! The refiner's check (R-k): the design and plan are committed, and the plan quotes every
//! criterion of the brief verbatim.
//!
//! Plan and `<id> <text>` are compared after the same normalisation: CRLF to LF, trailing
//! whitespace and leading indentation of every line dropped. A multi-line criterion must therefore
//! match as a block of lines, however the plan indents it.

use std::fs;
use std::path::Path;

use loom_core::kit::Brief;

use super::{CheckError, Failure, Report, git, safe_path};

pub(super) fn check(brief: &Brief, work: &Path) -> Result<Report, CheckError> {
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
    let design_file = safe_path::inside(work, design)?;
    let plan_file = safe_path::inside(work, plan)?;

    let mut report = Report::default();
    for (name, rel, file) in [("design", design, &design_file), ("plan", plan, &plan_file)] {
        if !file.is_file() {
            report
                .failures
                .push(Failure::new(format!("{name} missing: {rel}")));
        } else if !committed(work, rel)? {
            report
                .failures
                .push(Failure::new(format!("{name} not committed: {rel}")));
        }
    }
    if plan_file.is_file() {
        let text = fs::read_to_string(&plan_file).map_err(|source| CheckError::Io {
            what: format!("cannot read {plan}"),
            source,
        })?;
        let text = normalise(&text);
        for criterion in &story.criteria {
            let wanted = normalise(&format!("{} {}", criterion.id, criterion.text));
            if !text.contains(&wanted) {
                report.failures.push(Failure::new(format!(
                    "plan lacks {} verbatim",
                    criterion.id
                )));
            }
        }
    }
    Ok(report)
}

/// True when `rel` has no uncommitted change and a commit that touches it.
fn committed(work: &Path, rel: &str) -> Result<bool, CheckError> {
    if !git::run_ok(work, &["status", "--porcelain", "--", rel])?
        .trim()
        .is_empty()
    {
        return Ok(false);
    }
    let log = git::run(work, &["log", "-1", "--format=%H", "--", rel])?;
    Ok(log.ok && !log.stdout.trim().is_empty())
}

fn normalise(text: &str) -> String {
    text.lines().map(str::trim).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::normalise;

    #[test]
    fn normalise_ignores_line_ends_and_indentation() {
        assert_eq!(normalise("a  \r\n    b\r\n"), normalise("a\nb"));
        assert_ne!(normalise("a b"), normalise("a\nb"));
    }
}
