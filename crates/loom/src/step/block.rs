//! `block`: moves an item to `blocked`, naming the runs and why.

use loom_core::run::RunId;
use loom_core::state::{Cause, EpicState, ItemKind, ItemRef, StoryState, Target};

use super::{StepDeps, StepError, transition};

/// The `blocked` target of an item's kind.
pub(super) fn target(kind: ItemKind) -> Target {
    match kind {
        ItemKind::Epic => Target::Epic(EpicState::Blocked),
        ItemKind::Story => Target::Story(StoryState::Blocked),
    }
}

/// Blocks `item`; the cause names the latest of `runs`, and `note` is the reason. The note names
/// every run (the reconciler's does with what each said; a run it leaves out is added).
///
/// # Errors
/// [`StepError::Store`] when the state machine does not allow the move.
pub(super) async fn run(
    deps: &StepDeps,
    item: &ItemRef,
    runs: &[RunId],
    note: &str,
) -> Result<(), StepError> {
    let missing: Vec<String> = runs
        .iter()
        .map(ToString::to_string)
        .filter(|id| !note.contains(id.as_str()))
        .collect();
    let note = if missing.is_empty() {
        note.to_owned()
    } else {
        format!("{note} (runs {})", missing.join(", "))
    };
    block(deps, item, runs.last().copied(), &note).await
}

/// Blocks `item` with `run` and `note` as the cause. A story without a state is queued first: a
/// story has no state before `queued`, and a backlog story whose intake was not accepted moves
/// `queued` → `blocked` (R-w).
pub(super) async fn block(
    deps: &StepDeps,
    item: &ItemRef,
    run: Option<RunId>,
    note: &str,
) -> Result<(), StepError> {
    if item.kind == ItemKind::Story
        && deps
            .stores
            .state
            .current(&item.project, item.kind, &item.key)
            .await?
            .is_none()
    {
        let queued = Target::Story(StoryState::Queued);
        transition::apply(deps, item, queued, Cause::StorySeen { commit: None }).await?;
    }
    let cause = Cause::Blocked {
        run,
        note: note.to_owned(),
    };
    transition::apply(deps, item, target(item.kind), cause).await?;
    Ok(())
}
