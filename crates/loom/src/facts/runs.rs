//! The runs of an item as the reconciler sees them (R-e).

use loom_core::reconcile::{NotCounted, RunFact, RunOutcome, outcome};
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
            worked: worked(&row),
        });
    }
    Ok(facts)
}

/// Whether the run's worker had begun to work, so that the run cost something. Only a fault of Loom's
/// records it. A sign-in fails before the worker can begin; any other run is taken to have cost
/// something, so that what Loom spends unattended stays bounded (spec P05 §11.5).
fn worked(row: &RunRow) -> bool {
    // Its work was lost after it ended.
    if row.interrupted_at.is_some() {
        return true;
    }
    match &row.stop_cause {
        Some(StopCause::Loom { worked, .. }) => *worked,
        Some(StopCause::AuthFailed) => false,
        Some(
            StopCause::Completed
            | StopCause::Failed { .. }
            | StopCause::Cancelled
            | StopCause::Cap(_)
            | StopCause::NoPrice { .. }
            | StopCause::RateLimited { .. },
        )
        | None => true,
    }
}

/// How a stored run ended. A record without an end that does not run in this server was left by
/// a restart: it is `Interrupted` and uses no retry. An escalation wins over that too, as over every
/// other end ([`outcome`]).
async fn outcome_of(cx: &Cx<'_>, row: &RunRow) -> Result<RunOutcome, FactsError> {
    if row.ended_at.is_none() && cx.input.running_here.contains(&row.id) {
        return Ok(RunOutcome::Running);
    }
    let escalated = cx.stores.runs.escalated(row.id).await?;
    if escalated {
        return Ok(RunOutcome::Escalated);
    }
    // Work lost in a restart: interrupted whatever the run's own end was; its record stays.
    if row.interrupted_at.is_some() || row.ended_at.is_none() {
        return Ok(RunOutcome::NotCounted {
            why: NotCounted::Interrupted,
        });
    }
    let Some(cause) = &row.stop_cause else {
        return Ok(RunOutcome::Failed {
            note: "the run ended without a cause".to_owned(),
        });
    };
    let findings: Option<Vec<String>> =
        Report::stored(row).map(|r| r.failures.into_iter().map(|f| f.what).collect());
    Ok(outcome(cause, findings.as_deref(), escalated))
}
