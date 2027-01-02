//! The decider: who answers a worker's question, approves a design or plan, reviews a slicing
//! pull request and takes in an epic or story.
//!
//! This is the interface only. Loom's socket server, the steps and the loop call [`Decider`];
//! the real implementation comes with P11, and tests plug in a stand-in of their own.

mod context;
mod verdict;

use std::future::Future;
use std::pin::Pin;

use thiserror::Error;

use crate::kit::{AskDecider, DeciderReply};
use crate::state::ItemRef;

pub use context::{ApprovalCall, DeciderContext, SlicingPr};
pub use verdict::{IntakeVerdict, SlicingVerdict};

/// A boxed future, so [`Decider`] stays object-safe.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The decider could not decide.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DeciderError {
    /// The decider can't be reached right now; the call may be tried again later.
    #[error("the decider is unavailable: {0}")]
    Unavailable(String),
    /// The decider failed on this call.
    #[error("the decider failed: {0}")]
    Failed(String),
}

/// The decider.
pub trait Decider: Send + Sync {
    /// Whether the decider can be asked now. Cheap: Loom calls it before every run it starts, so that no
    /// paid worker is used to find out that nobody answers (spec P05 §11.2).
    fn available(&self) -> BoxFuture<'_, Result<(), DeciderError>>;

    /// Answers a worker's question.
    fn answer<'a>(
        &'a self,
        ask: &'a AskDecider,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>>;

    /// Approves the document the worker names (its bytes are in `call`), or returns it with
    /// reasons.
    fn approve<'a>(
        &'a self,
        ask: &'a AskDecider,
        ctx: &'a DeciderContext,
        call: &'a ApprovalCall<'a>,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>>;

    /// Reviews a slicing pull request.
    fn review_slicing<'a>(
        &'a self,
        pr: &'a SlicingPr,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<SlicingVerdict, DeciderError>>;

    /// Takes in an epic.
    fn intake_epic<'a>(
        &'a self,
        epic: &'a ItemRef,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>>;

    /// Takes in a story.
    fn intake_story<'a>(
        &'a self,
        story: &'a ItemRef,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>>;
}
