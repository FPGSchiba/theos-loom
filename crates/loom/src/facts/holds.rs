//! What is held, as the rules see it (spec P05 §11.3).

use loom_core::fault::Place;
use loom_core::reconcile::holds::{Hold, StepKind};

use super::{FactsError, GatherInput, Stores};

/// The holds that have not ended, and what the run records say of the account.
pub(super) async fn current(
    stores: &Stores,
    input: &GatherInput<'_>,
) -> Result<Vec<Hold>, FactsError> {
    let mut holds = input.holds.current().await?;
    holds.extend(account(stores, input).await?);
    Ok(holds)
}

/// The account's hold on every start, read from the run records, because nobody stores it yet: a
/// failed sign-in since the server started waits for a restart, a rate limit for its reset, or for
/// one poll interval after its run ended when the reset is unknown or had passed by then. A limit that has reset holds
/// nothing. It goes, with the reads of the run store it uses, once these ends are stored as holds.
async fn account(stores: &Stores, input: &GatherInput<'_>) -> Result<Option<Hold>, FactsError> {
    let hold = |what: &str, since, next_try| Hold {
        place: Place::Claude,
        kind: StepKind::Start,
        what: what.to_owned(),
        since,
        tries: 1,
        next_try,
        holds_back: Vec::new(),
    };
    if stores.runs.auth_failed_since(input.server_started).await? {
        let since = input.server_started.unix_timestamp();
        return Ok(Some(hold("the CLI's sign-in failed", since, None)));
    }
    let Some(limit) = stores.runs.latest_rate_limit().await? else {
        return Ok(None);
    };
    let ended = limit.ended_at.unix_timestamp();
    let poll = i64::try_from(input.poll_interval.as_secs()).unwrap_or(i64::MAX);
    let until = limit
        .resets_at
        .filter(|at| *at > ended)
        .unwrap_or_else(|| ended.saturating_add(poll.max(1)));
    Ok((input.now < until).then(|| hold("the plan's rate limit is reached", ended, Some(until))))
}
