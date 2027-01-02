//! The verdict on a captured run: what Loom's driver reads, and from where (spec §10.4).
//!
//! The view is the run's capture in the inspection repository. What GitHub answers (the pull
//! request, the branch's tip) or an export gives (the slicer's planning tree) is loaded first;
//! R4 and R8 read the inspection repository with the run's refs, the default branch as GitHub has it
//! at the verdict (`refs/runs/<id>/base`) among them.
//! Nothing here touches the worker's clone.

use loom_core::fault::Fault;
use loom_core::kit::{Brief, Role};
use loom_run::check::CheckError;
use loom_store::runs::DeciderCall;

use super::{Captured, Capturing, RunPlan, faults};
use crate::verdict::{
    self, BranchPrs, CapturedView, Evidence, PrFacts, Report, RulesRepo, ViewCaps,
};

/// The verdict on the work of the run of `plan` that `captured` holds, from the run's recorded
/// decider calls; its pull request is the one of the plan's branch of the plan's repository.
///
/// # Errors
/// Loom's fault, at its place, when a fact cannot be loaded or a check cannot be made. What the worker
/// left unreadable is a finding in the report.
pub(super) async fn verdict(
    capturing: &Capturing,
    plan: &RunPlan,
    brief: &Brief,
    captured: &Captured,
    calls: &[DeciderCall],
    prs: &dyn BranchPrs,
) -> Result<Report, Fault> {
    let of = |e: CheckError| faults::check(&e, plan);
    let config = capturing.config();
    let run = captured.capture().manifest.run;
    let mut view = CapturedView::new(
        captured.repo().clone(),
        captured.refs().clone(),
        captured.capture().clone(),
        ViewCaps {
            max_document_bytes: config.max_document_bytes,
            max_log_bytes: config.limits.max_log_bytes,
        },
    );
    match plan.role {
        Role::Implementer => {
            let tip = capturing.tip(plan).await?;
            let pr = pull_request(capturing, plan, tip.as_deref(), prs)
                .await
                .map_err(of)?;
            view = view.with_pr(pr).with_tip(tip);
            capturing.fetch_base(captured, plan, run).await?;
        }
        Role::Slicer => view = view.with_plan_tree().await.map_err(of)?,
        Role::Refiner => {}
    }
    verdict::verdict_captured(
        plan.role,
        brief.clone(),
        view,
        RulesRepo::inspection(captured.repo().path(), run, &plan.default_branch),
        Evidence::from_calls(&plan.item.key, calls),
    )
    .await
    .map_err(of)
}

/// Why a read of a pull request is tried again.
#[derive(Debug, thiserror::Error)]
enum Again {
    /// GitHub did not answer.
    #[error(transparent)]
    Check(#[from] CheckError),
    /// GitHub knows the push but has not taken it into the pull request yet, or never will: the
    /// pull request is from another branch, or the branch is not where it was.
    #[error("pull request #{} does not have the branch's head yet", .0.number)]
    Behind(Box<PrFacts>),
}

/// The pull request of the run's branch, read again for a moment while its head is not the branch's
/// `tip`: GitHub takes a push into a pull request a little later. The verdict judges what it is then.
async fn pull_request(
    capturing: &Capturing,
    plan: &RunPlan,
    tip: Option<&str>,
    prs: &dyn BranchPrs,
) -> Result<Option<PrFacts>, CheckError> {
    let read = capturing
        .backoff()
        .read("the pull request of the run's branch", || async {
            let pr = prs.of_branch(&plan.repo_slug, &plan.branch).await?;
            match pr {
                Some(pr) if pr.state == "OPEN" && tip.is_some_and(|tip| tip != pr.head) => {
                    Err(Again::Behind(Box::new(pr)))
                }
                other => Ok(other),
            }
        })
        .await;
    match read {
        Ok(pr) => Ok(pr),
        Err(Again::Behind(pr)) => Ok(Some(*pr)),
        Err(Again::Check(error)) => Err(error),
    }
}
