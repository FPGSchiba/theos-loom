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
mod captured;
mod evidence;
mod pr;
mod report;
mod rules;

use std::path::Path;

use loom_core::kit::{Brief, Role};
use loom_run::check::{self, CheckError, CloneView, RepoView};

pub use captured::{CapturedView, ViewCaps, export_caps};
pub use evidence::{Approval, Evidence};
pub use pr::{BranchPrs, GhCli, OfBranch, PrFacts, PrView};
pub use report::{Check, Finding, Report};
pub use rules::RulesRepo;

/// The verdict on the work of a worker of `role` in `work` against its `brief`, with the decider's
/// `evidence` and the run's pull request as `pr` finds it. It reads the clone `work` with git
/// ([`CloneView`]); [`verdict_on`] takes the view.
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
    let lookup = move |_: &Path| Ok(facts.clone());
    // A slicer's clone is its output folder.
    let dir = match role {
        Role::Slicer => check::output_dir(brief, work)?,
        Role::Refiner | Role::Implementer => work.to_path_buf(),
    };
    let view = CloneView::new(dir).with_pr(&lookup);
    verdict_on(role, brief, &view, &RulesRepo::clone_at(work), evidence).await
}

/// The verdict on the run `view` shows, of a worker of `role`, against its `brief` and the
/// decider's `evidence`. The role checks and the approvals read `view` only; R4 and R8 read
/// `rules` (the inspection repository on Loom's side).
///
/// # Errors
///
/// As [`verdict`].
pub async fn verdict_on(
    role: Role,
    brief: &Brief,
    view: &dyn RepoView,
    rules: &RulesRepo,
    evidence: &Evidence,
) -> Result<Report, CheckError> {
    match judged(role, brief, view, rules, evidence).await {
        // The worker's data is too large to judge (H5): the run fails its check, it is no error.
        Err(CheckError::TooLarge(why)) => Ok(Report {
            failures: vec![Finding::new(
                Check::Role,
                format!("the run's data is too large to check: {why}"),
            )],
            notes: Vec::new(),
        }),
        other => other,
    }
}

/// The verdict of [`verdict_on`], with a listing over its bound as an error.
async fn judged(
    role: Role,
    brief: &Brief,
    view: &dyn RepoView,
    rules: &RulesRepo,
    evidence: &Evidence,
) -> Result<Report, CheckError> {
    let facts = match role {
        Role::Implementer => view.pr()?,
        Role::Refiner | Role::Slicer => None,
    };
    let base = check::run_view(role, brief, view, Some(evidence.answered))?;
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
            .extend(approvals::findings(brief, view, evidence)?),
        Role::Implementer => {
            if let Some(facts) = &facts {
                report
                    .failures
                    .extend(rules::findings(brief, rules, facts).await?);
            }
        }
        Role::Slicer => {}
    }
    Ok(report)
}

/// The verdict on a captured run: [`verdict_on`] on a thread of its own.
///
/// [`CapturedView`] runs `git` and waits for it, so the whole verdict runs in
/// `tokio::task::spawn_blocking`; the async part (R4 and R8) is driven there by the runtime's
/// handle.
///
/// # Errors
///
/// As [`verdict`]; also [`CheckError::Git`] when the verdict's thread panics or is cancelled.
pub async fn verdict_captured(
    role: Role,
    brief: Brief,
    view: CapturedView,
    rules: RulesRepo,
    evidence: Evidence,
) -> Result<Report, CheckError> {
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        handle.block_on(verdict_on(role, &brief, &view, &rules, &evidence))
    })
    .await
    .map_err(|e| CheckError::Git(format!("the verdict's thread failed: {e}")))?
}
