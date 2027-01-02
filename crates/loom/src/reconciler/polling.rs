//! The poll a pass decides from, and its hold (spec P05 §11.2, §11.3). The poll is no step of an item, so
//! its kind is tried and ended here.
//!
//! A planning repo that cannot be polled costs only what is new there: the pass goes on from the last
//! poll. The poll waits for every hold on the planning repo, and for its own hold on the host, as long as
//! they are not due. Once they are, it goes, whoever else tries the same place: reading the planning repo
//! may be what ends the other step, as when Jann drops its epic.
//!
//! No other step polls, so nobody but the next poll ends its holds. One that git took as far as the
//! planning repo got past the host, whose hold would stop every start: that one ends then.

use std::sync::Arc;

use loom_core::fault::Place;
use loom_core::reconcile::holds::{Hold, StepKind};
use loom_store::holds::NextTry;

use super::holding::Holding;
use super::told::without_credentials;
use super::{PollSource, ReconcilerError};
use crate::poll::Poll;
use crate::step::{StepDeps, fault};

/// The poll of a pass: a new one or, when that is not asked for, held or not possible, the last one.
/// `None` when there is none yet and a new one is held.
///
/// # Errors
/// [`ReconcilerError::Poll`] when the poll failed and there is no earlier one;
/// [`ReconcilerError::Store`] when the holds cannot be read or written.
pub(super) async fn poll(
    holding: &Holding,
    deps: &StepDeps,
    source: PollSource,
) -> Result<Option<Arc<Poll>>, ReconcilerError> {
    let last = deps.poller.latest();
    if source == PollSource::Last && last.is_some() {
        return Ok(last);
    }
    let store = holding.store();
    let now = store.now().await?;
    let planning = Place::Repository {
        repo: deps.planning_repo.clone(),
    };
    let mut holds = store.current().await?;
    holds.retain(|hold| hold.kind == StepKind::Poll || hold.place == planning);
    if let Some(hold) = holds.iter().find(|hold| !is_due(hold, now)) {
        tracing::debug!(place = %hold.place, kind = %hold.kind, "the planning repo is not polled: {}", hold.what);
        return Ok(last);
    }
    holds.retain(|hold| hold.kind == StepKind::Poll);
    for hold in &holds {
        if !holding.tries(hold, now).await? {
            tracing::debug!(place = %hold.place, "the hold has changed; the next poll looks again");
            return Ok(last);
        }
    }
    let error = match deps.poller.poll().await {
        Ok(poll) => {
            for hold in &holds {
                holding.ends(hold).await?;
            }
            return Ok(Some(poll));
        }
        Err(error) => error,
    };
    if !holding.is_stopping() {
        let fault = fault::of_poll(&error, &deps.planning_repo);
        let its_try = holds.iter().any(|hold| hold.place == fault.place);
        holding
            .write(&fault, StepKind::Poll, NextTry::Gap, its_try)
            .await?;
        if fault.place == planning {
            for hold in holds.iter().filter(|hold| hold.place != planning) {
                holding.ends(hold).await?;
            }
        }
    }
    if last.is_none() {
        return Err(error.into());
    }
    let error = without_credentials(&error.to_string());
    tracing::warn!(%error, "the planning repo cannot be polled; the pass goes on from the last poll");
    Ok(last)
}

fn is_due(hold: &Hold, now: i64) -> bool {
    hold.next_try.is_some_and(|at| at <= now)
}
