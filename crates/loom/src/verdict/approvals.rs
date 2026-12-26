//! R-v: the refiner's design and plan are approved, and not changed since.
//!
//! An approval is bound to the document's content (decision 0058, spec 10.5, H9): the decider
//! approved bytes whose sha-256 Loom computed, and the approval holds while the document's blob at
//! `HEAD` hashes to an approved hash. "Not changed since" follows from that: a change makes a new
//! hash that no approval has. Only the approvals of this run and story are in the evidence
//! ([`Evidence::from_calls`]). The builder-check answer and the dispatch counts are the worker's
//! claims and no verdict here rests on them.

use loom_core::kit::Brief;
use loom_run::check::{CheckError, RepoView, Rev};

use super::evidence::{Approval, Evidence};
use super::report::{Check, Finding};
use crate::digest::sha256_hex;

/// The findings about the approvals of the brief's design and plan.
pub(super) fn findings(
    brief: &Brief,
    view: &dyn RepoView,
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
        if let Some(what) = missing(name, path, view, evidence)? {
            out.push(Finding::new(Check::Approvals, what));
        }
    }
    Ok(out)
}

fn bare(path: &str) -> &str {
    path.strip_prefix("./").unwrap_or(path)
}

/// Why `path` has no valid approval; `None` when it has one.
fn missing(
    name: &str,
    path: &str,
    view: &dyn RepoView,
    evidence: &Evidence,
) -> Result<Option<String>, CheckError> {
    let mine: Vec<&Approval> = evidence
        .approvals
        .iter()
        .filter(|a| bare(&a.document) == bare(path))
        .collect();
    if mine.is_empty() {
        return Ok(Some(format!(
            "the {name} {path} is not approved: ask the decider for approval of it"
        )));
    }
    let Some(blob) = view.blob_at(Rev::Head, bare(path))? else {
        return Ok(Some(format!(
            "the {name} {path} is not committed, so no approval of it holds"
        )));
    };
    let hash = sha256_hex(&blob);
    if mine.iter().any(|a| a.sha256 == hash) {
        return Ok(None);
    }
    Ok(Some(format!(
        "the {name} {path} changed after its approval: ask the decider for approval again"
    )))
}
