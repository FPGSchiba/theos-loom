//! The verdict on a captured run: what Loom's driver reads, and from where (spec §10.4).
//!
//! The view is the run's capture in the inspection repository. What GitHub answers (the pull
//! request, the branch's tip) or an export gives (the slicer's planning tree) is loaded first;
//! R4 and R8 read the inspection repository with the run's refs and `refs/remotes/origin/<base>`.
//! Nothing here touches the worker's clone.

use loom_core::kit::{Brief, Role};
use loom_run::check::CheckError;
use loom_store::runs::DeciderCall;

use super::{Captured, Capturing, RunPlan};
use crate::verdict::{self, BranchPrs, CapturedView, Evidence, Report, RulesRepo, ViewCaps};

/// The verdict on the work of the run of `plan` that `captured` holds, from the run's recorded
/// decider calls; its pull request is the one of the plan's branch of the plan's repository.
///
/// # Errors
/// [`CheckError`] when a fact cannot be loaded or a check cannot be made.
pub(super) async fn verdict(
    capturing: &Capturing,
    plan: &RunPlan,
    brief: &Brief,
    captured: &Captured,
    calls: &[DeciderCall],
    prs: &dyn BranchPrs,
) -> Result<Report, CheckError> {
    let config = capturing.config();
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
            let (remote, backoff) = (capturing.remote(), capturing.backoff());
            let pr = backoff
                .read("the pull request of the run's branch", || {
                    prs.of_branch(&plan.repo_slug, &plan.branch)
                })
                .await?;
            let tip = backoff
                .read("the tip of the run's branch", || {
                    remote.tip(&plan.repo_url, &plan.branch)
                })
                .await
                .map_err(|e| CheckError::Git(e.to_string()))?;
            view = view.with_pr(pr).with_tip(tip);
        }
        Role::Slicer => view = view.with_plan_tree().await?,
        Role::Refiner => {}
    }
    let run = captured.capture().manifest.run;
    verdict::verdict_captured(
        plan.role,
        brief.clone(),
        view,
        RulesRepo::inspection(captured.repo().path(), run),
        Evidence::from_calls(&plan.item.key, calls),
    )
    .await
}
