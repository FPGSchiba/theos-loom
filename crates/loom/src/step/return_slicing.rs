//! Returns a slicing pull request (R-o): the verdict with its reasons is recorded, and the pull
//! request is closed with them. The reconciler then slices the epic again. One that Jann merged or
//! closed meanwhile is recorded as what it is: his merge brought its stories, so nothing is sliced
//! again.

use loom_core::decider::SlicingVerdict;
use loom_core::state::ItemRef;
use loom_store::runs::PrState;

use super::{StepDeps, StepError, merge_slicing};

/// Returns slicing pull request `number` of `epic` for `reasons`.
///
/// # Errors
/// [`StepError`] when `gh` or a store fails; the verdict stays recorded then, and the next slicer's
/// start looks at the pull request again (`leftovers`).
pub(super) async fn run(
    deps: &StepDeps,
    epic: &ItemRef,
    number: u64,
    reasons: Vec<String>,
) -> Result<(), StepError> {
    let repo = &deps.planning_repo;
    let comment = format!(
        "Loom returned this slicing: {}. The epic is sliced again.",
        reasons.join("; ")
    );
    deps.stores
        .verdicts
        .record_slicing(repo, number, &SlicingVerdict::Returned { reasons })
        .await?;
    match deps.gh_for(repo).view(repo, number).await?.state.as_str() {
        "MERGED" => return merge_slicing::record(deps, epic, number).await,
        "CLOSED" => {}
        _ => deps.gh_for(repo).close(repo, number, &comment).await?,
    }
    deps.stores
        .runs
        .pr_state(repo, number, PrState::Closed)
        .await?;
    Ok(())
}
