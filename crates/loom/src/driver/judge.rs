//! The verdict on a captured run: what Loom's driver reads, and from where (spec §10.4).
//!
//! The view is the run's capture in the inspection repository. What GitHub answers (the pull
//! request, the branch's tip) or an export gives (the slicer's planning tree) is loaded first;
//! R4 and R8 read the inspection repository with the run's refs, the default branch as GitHub has it
//! at the verdict (`refs/runs/<id>/base`) among them.
//! Nothing here touches the worker's clone.

use loom_core::kit::{Brief, Role};
use loom_run::check::CheckError;
use loom_store::runs::DeciderCall;

use super::{Captured, Capturing, RunPlan};
use crate::verdict::{self, BranchPrs, CapturedView, Evidence, Report, RulesRepo, ViewCaps};

/// What a verdict takes from GitHub.
pub(super) struct GitHubFacts<'a> {
    /// Who finds the pull request of a branch.
    pub(super) prs: &'a dyn BranchPrs,
    /// Where the run's branch was when its worker had stopped, or why that is not known.
    pub(super) tip: Result<Option<String>, CheckError>,
}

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
    github: GitHubFacts<'_>,
) -> Result<Report, CheckError> {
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
            let pr = capturing
                .backoff()
                .read("the pull request of the run's branch", || {
                    github.prs.of_branch(&plan.repo_slug, &plan.branch)
                })
                .await?;
            view = view.with_pr(pr).with_tip(github.tip?);
            capturing.fetch_base(captured, plan, run).await?;
        }
        Role::Slicer => view = view.with_plan_tree().await?,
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
}
