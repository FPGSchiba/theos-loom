//! The runs of an item as the reconciler sees them (R-e).

use loom_core::kit::Outcome;
use loom_core::reconcile::{NotCounted, RunFact, RunOutcome, outcome};
use loom_core::state::{ItemKind, ItemRef};
use loom_store::runs::RunRow;

use super::{Cx, FactsError};
use crate::verdict::Report;

/// How many runs of this project run in this server now.
pub(super) async fn running(cx: &Cx<'_>) -> Result<usize, FactsError> {
    let open = cx.stores.runs.open().await?;
    Ok(open
        .iter()
        .filter(|r| r.project == cx.input.project && cx.input.running_here.contains(&r.id))
        .count())
}

/// The runs of `item` since its last move to `queued` (stories) or `intake` (epics), oldest first.
pub(super) async fn of(cx: &Cx<'_>, item: &ItemRef) -> Result<Vec<RunFact>, FactsError> {
    let rows = match item.kind {
        ItemKind::Story => cx.stores.runs.runs_of(&item.project, &item.key).await?,
        ItemKind::Epic => {
            cx.stores
                .runs
                .epic_runs_of(&item.project, &item.key)
                .await?
        }
    };
    let mut facts = Vec::with_capacity(rows.len());
    for row in rows {
        facts.push(RunFact {
            id: row.id,
            role: row.role,
            attempt: row.attempt,
            outcome: outcome_of(cx, &row).await?,
        });
    }
    Ok(facts)
}

/// How a stored run ended. A record without an end that does not run in this server was left by
/// a restart: it is `Interrupted` and uses no retry.
async fn outcome_of(cx: &Cx<'_>, row: &RunRow) -> Result<RunOutcome, FactsError> {
    // Work lost in a restart: interrupted whatever the run's own end was; its record stays.
    if row.interrupted_at.is_some() {
        return Ok(RunOutcome::NotCounted {
            why: NotCounted::Interrupted,
        });
    }
    if row.ended_at.is_none() {
        return Ok(if cx.input.running_here.contains(&row.id) {
            RunOutcome::Running
        } else {
            RunOutcome::NotCounted {
                why: NotCounted::Interrupted,
            }
        });
    }
    let Some(cause) = &row.stop_cause else {
        return Ok(RunOutcome::Failed {
            note: "the run ended without a cause".to_owned(),
        });
    };
    let calls = cx.stores.runs.calls(row.id).await?;
    let escalated = calls
        .iter()
        .filter_map(|c| c.reply.as_ref())
        .any(|r| r.outcome == Outcome::Escalated);
    Ok(outcome(cause, verdict_passed(row), escalated))
}

/// Whether Loom's verdict on the run passed; no verdict, or one that does not read, did not.
fn verdict_passed(row: &RunRow) -> bool {
    let Some(value) = &row.verdict else {
        return false;
    };
    match serde_json::from_value::<Report>(value.clone()) {
        Ok(report) => report.passed(),
        Err(e) => {
            tracing::warn!(run = %row.id, error = %e, "the stored verdict does not read");
            false
        }
    }
}
