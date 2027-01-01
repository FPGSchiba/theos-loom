//! The reconciler's rules (spec P05 R-c, §5.3): one pure function from the facts of a pass to
//! the steps that move every epic and story on.
//!
//! The `loom` crate gathers [`Facts`] from the planning repo, PostgreSQL and GitHub, calls
//! [`next_steps`], and executes each [`Step`] in its own module. Nothing here does I/O or reads a
//! clock. P08 filters and orders the steps.

mod facts;
mod failure;
pub mod holds;
mod rules;
mod step;

pub use facts::{
    Facts, ItemFacts, Mark, NotCounted, PrFact, PrState, RunFact, RunOutcome, SlicingMode,
};
pub use failure::outcome;
pub use rules::{SlicingHolder, Waiting};
pub use step::Step;

/// What one pass decides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// The next steps, as [`next_steps`] gives them.
    pub steps: Vec<Step>,
    /// The epics whose slicer does not start because another slicing is out.
    pub waiting: Vec<Waiting>,
}

/// The next steps of every item, and which epics wait for another's slicing.
#[must_use]
pub fn decide(facts: &Facts) -> Decision {
    rules::decide(facts)
}

/// The next steps of every item, in a stable order (items by key), at most one per item: the
/// reconciler runs an item's steps one at a time, so a follow-up step comes from what the first
/// recorded, on a later pass.
#[must_use]
pub fn next_steps(facts: &Facts) -> Vec<Step> {
    decide(facts).steps
}

#[cfg(test)]
mod tests;
