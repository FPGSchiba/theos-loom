//! The stub decider's reply, as a plain function: the MCP server of `examples/stub_decider.rs`
//! includes this file, and `tests/stub_decider.rs` tests it without any MCP.

use loom_core::kit::{AskDecider, AskKind, DecidedBy, DeciderReply, Outcome};

/// What the stub answers to every call: decide by the directives and record the assumption.
pub const ANSWER: &str = "Decide by the directives and record your assumption in the design.";

/// The reply to `ask`: `Approved` for an approval, `Answered` for a question; always decided by
/// the stand-in.
pub fn reply(ask: &AskDecider) -> DeciderReply {
    let outcome = match ask.kind {
        AskKind::Approval => Outcome::Approved,
        AskKind::Question => Outcome::Answered,
    };
    DeciderReply {
        outcome,
        answer: ANSWER.to_owned(),
        reasons: Vec::new(),
        decided_by: DecidedBy::StandIn,
    }
}
