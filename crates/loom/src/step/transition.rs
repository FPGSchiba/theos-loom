//! The one way a step moves an item: through `StateStore::apply` with an idempotency key.

use loom_core::run::RunId;
use loom_core::state::{Actor, Cause, ItemRef, Target};
use loom_store::StoreError;
use loom_store::state::MoveRequest;

use super::StepDeps;

/// The run a cause names, if it names one.
fn run_of(cause: &Cause) -> Option<RunId> {
    match cause {
        Cause::RunStarted { run } | Cause::RunSucceeded { run } | Cause::RunFailed { run, .. } => {
            Some(*run)
        }
        Cause::Blocked { run, .. } => *run,
        _ => None,
    }
}

/// Moves `item` to `to` as Loom; returns whether it moved (`false`: it was there already).
///
/// The idempotency key is made from the item, the target, the cause's run and the number of moves
/// the item has had: a step that is run again after a crash asks for the same key and moves once,
/// while a later, separate move to the same state (after an unblock) gets a new one.
///
/// # Errors
/// [`StoreError`] when the store refuses the move or fails.
pub(super) async fn apply(
    deps: &StepDeps,
    item: &ItemRef,
    to: Target,
    cause: Cause,
) -> Result<bool, StoreError> {
    let state = &deps.stores.state;
    let current = state.current(&item.project, item.kind, &item.key).await?;
    if current.is_some_and(|c| c.status.name() == to.name()) {
        return Ok(false);
    }
    let moves = state
        .events(&item.project, item.kind, &item.key)
        .await?
        .len();
    let run = run_of(&cause).map_or_else(|| "-".to_owned(), |r| r.to_string());
    let idempotency_key = format!(
        "step:{}:{}:{}:{run}:{moves}",
        item.kind,
        item.key,
        to.name()
    );
    state
        .apply(&MoveRequest {
            item: item.clone(),
            to,
            actor: Actor::Loom,
            cause,
            idempotency_key,
        })
        .await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use loom_core::run::RunId;
    use loom_core::state::Cause;

    use super::run_of;

    #[test]
    fn only_the_causes_that_name_a_run_give_one() {
        let run = RunId::new();
        assert_eq!(run_of(&Cause::RunStarted { run }), Some(run));
        assert_eq!(run_of(&Cause::RunSucceeded { run }), Some(run));
        assert_eq!(
            run_of(&Cause::Blocked {
                run: Some(run),
                note: String::new()
            }),
            Some(run)
        );
        assert_eq!(run_of(&Cause::IntakeAccepted), None);
        assert_eq!(run_of(&Cause::StoriesMerged), None);
    }
}
