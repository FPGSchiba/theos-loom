//! The reconciler's rules (spec P05 R-c, §5.3): one pure function from the facts of a pass to
//! the steps that move every epic and story on.
//!
//! The `loom` crate gathers [`Facts`] from the planning repo, PostgreSQL and GitHub, calls
//! [`next_steps`], and executes each [`Step`] in its own module. Nothing here does I/O or reads a
//! clock. P08 filters and orders the steps.

mod facts;
mod failure;
pub mod holds;
mod row;
mod rules;
mod step;

pub use facts::{
    Facts, ItemFacts, Mark, NotCounted, PrFact, PrState, RunFact, RunOutcome, SlicingMode,
};
pub use failure::{RunRecord, RunStage, outcome};
pub use rules::{Later, SlicingHolder, Waiting};
pub use step::Step;

use crate::fault::Place;
use holds::StepKind;

/// What one pass decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// The next steps, as [`next_steps`] gives them.
    pub steps: Vec<Step>,
    /// The epics whose slicer does not start because another slicing is out.
    pub waiting: Vec<Waiting>,
    /// The items whose next run waits because Loom ended the last ones in a row (spec §11.5).
    pub later: Vec<Later>,
    /// The holds that a step of `steps` tries: their next try moves on before it runs.
    pub tried: Vec<(Place, StepKind)>,
    /// What each hold holds back: its place and kind, and the key of an item.
    pub held: Vec<(Place, StepKind, String)>,
    /// The holds that no step of their kind is due to try any more. A [`StepKind::Poll`] hold never
    /// is one: the poll is no step of an item.
    pub over: Vec<(Place, StepKind)>,
}

/// The next steps of every item, and which epics wait for another's slicing.
#[must_use]
pub fn decide(facts: &Facts) -> Decision {
    rules::decide(facts)
}

/// The next steps of every item, in a stable order (items by key, but a step that tries a hold may
/// come before its turn), at most one per item: the
/// reconciler runs an item's steps one at a time, so a follow-up step comes from what the first
/// recorded, on a later pass.
#[must_use]
pub fn next_steps(facts: &Facts) -> Vec<Step> {
    decide(facts).steps
}

#[cfg(test)]
mod tests;
