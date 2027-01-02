//! Runs in a row that Loom ended (spec P05 §11.5): an item whose paid runs keep ending so waits
//! longer and longer before the next one, and is never blocked for it.

use super::facts::{NotCounted, RunFact, RunOutcome};
use super::holds::row_wait;

/// How long an item rests after such a row.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Rest {
    /// No run of it starts before this time, as Unix seconds.
    pub(super) until: i64,
    /// Why, naming the last run of the row.
    pub(super) what: String,
}

/// The rest that the row at the end of a step's runs (`of_role`, oldest first) asks for; `None`
/// when it asks for none. It is read from the records alone, so a crash cannot lose it. As long as
/// the last end is not recorded, the rest counts from `now`.
pub(super) fn rest(of_role: &[&RunFact], now: i64) -> Option<Rest> {
    // The last run first.
    let row: Vec<&RunFact> = of_role
        .iter()
        .rev()
        .map_while(|run| counts(run).map(|counted| (*run, counted)))
        .filter_map(|(run, counted)| counted.then_some(run))
        .collect();
    let last = row.first()?;
    let wait = i64::try_from(row_wait(row.len())).unwrap_or(i64::MAX);
    if wait == 0 {
        return None;
    }
    Some(Rest {
        until: last.ended_at.unwrap_or(now).saturating_add(wait),
        what: format!(
            "Loom ended the last {} runs of the {} itself, most recently run {}",
            row.len(),
            last.role,
            last.id
        ),
    })
}

/// Whether `run` counts in the row: `Some(false)` when it neither counts nor breaks it, `None` when
/// it breaks it.
fn counts(run: &RunFact) -> Option<bool> {
    match &run.outcome {
        RunOutcome::NotCounted { why } => Some(match why {
            // A reset that had passed when the run ended says nothing of when the limit ends.
            NotCounted::RateLimited { resets_at } => {
                resets_at.is_none_or(|at| run.ended_at.is_none_or(|ended| at <= ended))
            }
            NotCounted::AuthFailed | NotCounted::Interrupted | NotCounted::Fault { .. } => {
                run.worked
            }
        }),
        RunOutcome::Running
        | RunOutcome::Unsettled
        | RunOutcome::Passed
        | RunOutcome::Failed { .. }
        | RunOutcome::Escalated => None,
    }
}
