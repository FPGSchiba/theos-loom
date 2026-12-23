//! `review_slicing` (R-o): the decider's verdict on the epic's slicing pull request. A returned
//! slicing is closed with the reasons as the comment; the epic is sliced again by `retry`.

use loom_core::decider::{DeciderContext, SlicingPr, SlicingVerdict};
use loom_core::state::ItemRef;
use loom_store::runs::PrState;

use super::finish::passed;
use super::{StepDeps, StepError};

/// Asks the decider about slicing pull request `number` of `epic` and records its verdict.
///
/// # Errors
/// [`StepError`] when the pull request is not Loom's, the decider fails or `gh` fails closing a
/// returned one (the verdict stays recorded; `retry` closes the pull request if it is still open).
pub(super) async fn run(deps: &StepDeps, epic: &ItemRef, number: u64) -> Result<(), StepError> {
    let repo = &deps.planning_repo;
    let pr = deps
        .stores
        .runs
        .pr_for(repo, number)
        .await?
        .ok_or_else(|| StepError::NoPullRequest {
            key: epic.key.clone(),
            branch: format!("#{number}"),
        })?;
    let slicer = deps
        .stores
        .runs
        .get(pr.run)
        .await?
        .ok_or_else(|| StepError::Run {
            run: pr.run,
            reason: "it has no record".to_owned(),
        })?;
    let slicing = SlicingPr {
        repo: repo.clone(),
        number,
        epic: epic.clone(),
        plan_check_clean: passed(&slicer),
    };
    let ctx = DeciderContext {
        project: deps.project.clone(),
        item: epic.clone(),
        run: Some(pr.run),
        work: None,
        brief: None,
    };
    let verdict = deps.decider.review_slicing(&slicing, &ctx).await?;
    deps.stores
        .verdicts
        .record_slicing(repo, number, &verdict)
        .await?;
    if let SlicingVerdict::Returned { reasons } = &verdict {
        let comment = format!(
            "Loom returned this slicing: {}. The epic is sliced again.",
            reasons.join("; ")
        );
        deps.gh_for(repo).close(repo, number, &comment).await?;
        deps.stores
            .runs
            .pr_state(repo, number, PrState::Closed)
            .await?;
    }
    Ok(())
}
