//! The runs of an item as the reconciler sees them (R-e).

use loom_core::reconcile::{RunFact, RunOutcome, RunRecord, RunStage, outcome};
use loom_core::run::StopCause;
use loom_core::state::{ItemKind, ItemRef};
use loom_store::runs::RunRow;
use time::OffsetDateTime;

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
            ended_at: row.ended_at.map(OffsetDateTime::unix_timestamp),
            // An end always says it; an open record without one counts as if it had.
            worked: row.worked.unwrap_or(true),
        });
    }
    Ok(facts)
}

/// How a stored run ended, or that it runs. A record without an end that does not run in this server
/// was left by a restart.
async fn outcome_of(cx: &Cx<'_>, row: &RunRow) -> Result<RunOutcome, FactsError> {
    if row.ended_at.is_none() && cx.input.running_here.contains(&row.id) {
        return Ok(RunOutcome::Running);
    }
    let escalated = cx.stores.runs.escalated(row.id).await?;
    Ok(outcome_of_ended(row, escalated))
}

/// How the run of the record `row` ended, or that it has to be settled first ([`outcome`]);
/// `escalated` says whether the decider escalated a call of it. One that a restart left without an end
/// is interrupted.
pub(crate) fn outcome_of_ended(row: &RunRow, escalated: bool) -> RunOutcome {
    let cause = match &row.stop_cause {
        Some(cause) => cause,
        None if row.ended_at.is_none() => &StopCause::Cancelled,
        None => {
            return RunOutcome::Failed {
                note: "the run ended without a cause".to_owned(),
            };
        }
    };
    let findings: Option<Vec<String>> =
        Report::stored(row).map(|r| r.failures.into_iter().map(|f| f.what).collect());
    outcome(&RunRecord {
        role: row.role,
        cause,
        verdict: findings.as_deref(),
        escalated,
        interrupted: row.interrupted_at.is_some(),
        stage: if row.closed_at.is_some() {
            RunStage::Closed
        } else if row.captured_at.is_some() {
            RunStage::Captured
        } else {
            RunStage::Ended
        },
    })
}
