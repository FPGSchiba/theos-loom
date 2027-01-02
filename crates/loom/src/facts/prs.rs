//! `pr`: a story's pull request, or the one of an epic's latest slicer run.

use loom_core::reconcile::{PrFact, PrState};
use loom_core::state::{ItemKind, ItemRef};
use loom_store::runs::PrState as StoredState;

use super::{Cx, FactsError};

/// The pull request of the item's latest run that opened one, with the state last recorded. For
/// an epic it carries the decider's verdict on the slicing and, once merged, Loom's own merge
/// commit; the state is as last recorded (the steps read it from GitHub and record it).
pub(super) async fn of(cx: &Cx<'_>, item: &ItemRef) -> Result<Option<PrFact>, FactsError> {
    let rows = cx
        .stores
        .runs
        .prs_of(&item.project, item.kind, &item.key)
        .await?;
    let Some(row) = rows.last() else {
        return Ok(None);
    };
    let slicing = match item.kind {
        ItemKind::Epic => cx.stores.verdicts.slicing(&row.repo, row.number).await?,
        ItemKind::Story => None,
    };
    let state = match row.state {
        StoredState::Open => PrState::Open,
        StoredState::Closed => PrState::Closed,
        StoredState::Merged => PrState::Merged {
            commit: slicing
                .as_ref()
                .and_then(|s| s.merge_commit().map(str::to_owned)),
        },
    };
    Ok(Some(PrFact {
        number: row.number,
        run: row.run,
        state,
        verdict: slicing.map(|s| s.verdict),
    }))
}
