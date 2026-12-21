//! R-v: the refiner's design and plan are approved, and not changed since.
//!
//! An approval holds when the decider approved the document and
//! `git log <head>..HEAD -- <document>` is empty in the clone: nothing touched the document after
//! the clone was at `head`, the commit of the call (T5, the git CLI).

use std::path::Path;

use loom_core::kit::Brief;
use loom_run::check::CheckError;

use super::evidence::{Approval, Evidence};
use super::report::{Check, Finding};

/// The findings about the approvals of the brief's design and plan.
pub(super) fn findings(
    brief: &Brief,
    work: &Path,
    evidence: &Evidence,
) -> Result<Vec<Finding>, CheckError> {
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
    let mut out = Vec::new();
    for (name, path) in [("design", design), ("plan", plan)] {
        if let Some(what) = missing(name, path, work, evidence) {
            out.push(Finding::new(Check::Approvals, what));
        }
    }
    Ok(out)
}

fn bare(path: &str) -> &str {
    path.strip_prefix("./").unwrap_or(path)
}

/// Why `path` has no valid approval; `None` when it has one.
fn missing(name: &str, path: &str, work: &Path, evidence: &Evidence) -> Option<String> {
    let mine: Vec<&Approval> = evidence
        .approvals
        .iter()
        .filter(|a| bare(&a.document) == bare(path))
        .collect();
    if mine.is_empty() {
        return Some(format!(
            "the {name} {path} is not approved: ask the decider for approval of it"
        ));
    }
    let mut changed = false;
    for approval in mine {
        match changed_since(work, &approval.head, bare(path)) {
            Some(false) => return None,
            Some(true) => changed = true,
            None => {}
        }
    }
    Some(if changed {
        format!("the {name} {path} changed after its approval: ask the decider for approval again")
    } else {
        format!(
            "the approval of the {name} {path} records no head commit the clone has: \
             ask the decider for approval again"
        )
    })
}

/// Whether `document` has a commit since `head`; `None` when git cannot tell (no such `head`).
fn changed_since(work: &Path, head: &str, document: &str) -> Option<bool> {
    if head.is_empty() || head.starts_with('-') {
        return None;
    }
    let range = format!("{head}..HEAD");
    let out = loom_run::clone_git::run(
        work,
        &[
            "log".as_ref(),
            "--format=%H".as_ref(),
            range.as_ref(),
            "--".as_ref(),
            document.as_ref(),
        ],
    )
    .ok()
    .filter(|out| out.ok)?;
    Some(!out.stdout.trim().is_empty())
}
