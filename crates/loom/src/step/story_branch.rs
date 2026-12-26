//! The story branch on the remote (R-f, R-g). Only Loom's runs of the story write it, one at a time,
//! so Loom may replace what one of them left there, always with `--force-with-lease`; a commit that
//! none of them made is somebody's work and is never overwritten.

use loom_core::state::ItemRef;
use loom_store::runs::RunRow;

use super::repos::ComponentRepo;
use super::{StepDeps, StepError, block};

/// What Loom may replace on the story branch.
pub(super) enum Lease {
    /// The commit the branch is at, made by a run of the story; empty when there is no branch.
    At(String),
    /// Nothing: the branch is at a commit no run of Loom made. Why, in plain words.
    Foreign(String),
}

/// Whether one of the story's `runs` left the branch at `tip`: its head as Loom captured it, where
/// the branch was when it ended (a push whose capture failed, or that a later commit replaced), or
/// the commit it started from.
fn is_loom_s(runs: &[RunRow], tip: &str) -> bool {
    runs.iter().any(|r| {
        r.head_commit.as_deref() == Some(tip)
            || r.remote_tip.as_deref() == Some(tip)
            || r.base_commit == tip
    })
}

/// What Loom may replace now on the branch of `row`, a run of `item`.
pub(super) async fn lease(
    deps: &StepDeps,
    item: &ItemRef,
    row: &RunRow,
    repo: &ComponentRepo,
) -> Result<Lease, StepError> {
    let Some(tip) = deps.component_remote.tip(&repo.url, &row.branch).await? else {
        return Ok(Lease::At(String::new()));
    };
    let runs = deps.stores.runs.runs_of(&item.project, &item.key).await?;
    Ok(if is_loom_s(&runs, &tip) {
        Lease::At(tip)
    } else {
        Lease::Foreign(format!(
            "the story branch `{}` is at {tip}, a commit no run of Loom made; Loom did not \
             overwrite it",
            row.branch
        ))
    })
}

/// Sets the branch of `row`, a run of `item` that failed, back to `to`, unless it is there or does
/// not exist. `false` when the item was blocked instead.
pub(super) async fn reset(
    deps: &StepDeps,
    item: &ItemRef,
    row: &RunRow,
    repo: &ComponentRepo,
    to: &str,
) -> Result<bool, StepError> {
    let tip = match lease(deps, item, row, repo).await? {
        Lease::At(tip) if tip.is_empty() || tip == to => return Ok(true),
        Lease::At(tip) => tip,
        Lease::Foreign(why) => {
            block::block(deps, item, Some(row.id), &format!("{why} (run {})", row.id)).await?;
            return Ok(false);
        }
    };
    let remote = &deps.component_remote;
    let inspection = deps.driver.inspection(&repo.slug).await?;
    remote
        .fetch_into(&inspection, &repo.url, &row.branch, to)
        .await?;
    match remote
        .force_branch(&inspection, &repo.url, &row.branch, Some(to), &tip)
        .await
    {
        Ok(()) => Ok(true),
        Err(StepError::StaleBranch { branch, detail }) => {
            let note = format!(
                "the story branch `{branch}` moved while Loom reset it; Loom did not overwrite \
                 it (run {}): {detail}",
                row.id
            );
            block::block(deps, item, Some(row.id), &note).await?;
            Ok(false)
        }
        Err(other) => Err(other),
    }
}
