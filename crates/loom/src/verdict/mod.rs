//! The verdict of a run (spec R-m, R-v): P04's check of the role, plus what P06's contract rules
//! and the decider's approvals add.
//!
//! Loom's driver computes it after each run to decide pass or fail; the stop hook and
//! `loom kit check` inside the container compute the same verdict from the run's logs. The
//! refiner needs the decisions count and a valid approval of its design and plan; the implementer
//! needs R8 (Conventional Commits and the `Loom-Story` and `Loom-Run` trailers of its commits and
//! of the pull request body) and R4 (a tag for every criterion of the story).
//! `loom-run::check` keeps P04's parts; this module is above `loom-gate`, which it needs.

mod approvals;
mod evidence;
mod pr;
mod report;
mod rules;

use std::path::Path;

use loom_core::kit::{Brief, Role};
use loom_run::check::{self, CheckError};

pub use evidence::{Approval, Evidence};
pub use pr::{GhCli, PrFacts, PrView};
pub use report::{Check, Finding, Report};

/// The verdict on the work of a worker of `role` in `work` against its `brief`, with the decider's
/// `evidence` and the run's pull request as `pr` finds it.
///
/// # Errors
///
/// [`CheckError`] when a check could not be made (a brief of another role, a path outside the work
/// tree, git or `gh` not running); a failing check is a finding in the [`Report`].
pub async fn verdict(
    role: Role,
    brief: &Brief,
    work: &Path,
    evidence: &Evidence,
    pr: &dyn PrView,
) -> Result<Report, CheckError> {
    let facts = match role {
        Role::Implementer => pr.pr(work).await?,
        Role::Refiner | Role::Slicer => None,
    };
    let seen = facts.clone();
    let lookup = move |_: &Path| {
        Ok(seen.clone().map(|p| check::PrView {
            state: p.state,
            head_ref_name: String::new(),
        }))
    };
    let base = check::run_with(role, brief, work, Some(evidence.answered), &lookup)?;
    let mut report = Report {
        failures: base
            .failures
            .into_iter()
            .map(|f| Finding::new(Check::Role, f.what))
            .collect(),
        notes: base.notes,
    };
    match role {
        Role::Refiner => report
            .failures
            .extend(approvals::findings(brief, work, evidence)?),
        Role::Implementer => {
            if let Some(facts) = &facts {
                report
                    .failures
                    .extend(rules::findings(brief, work, facts).await?);
            }
        }
        Role::Slicer => {}
    }
    Ok(report)
}
