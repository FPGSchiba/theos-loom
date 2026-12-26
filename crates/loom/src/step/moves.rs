//! `move`: a state move the reconciler asked for.

use loom_core::state::{Cause, ItemRef, Target};

use super::{StepDeps, StepError, transition};

/// Moves `item` to `to` because of `cause`.
///
/// # Errors
/// [`StepError::Store`] when the move is refused.
pub(super) async fn run(
    deps: &StepDeps,
    item: &ItemRef,
    to: Target,
    cause: &Cause,
) -> Result<(), StepError> {
    transition::apply(deps, item, to, cause.clone()).await?;
    Ok(())
}
