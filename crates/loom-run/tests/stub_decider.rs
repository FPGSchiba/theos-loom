//! The stub decider's reply logic (no MCP): what the live kit test's `ask_decider` server answers.

#[path = "support/decider_reply.rs"]
mod decider_reply;

use decider_reply::{ANSWER, reply};
use loom_core::kit::{AskDecider, AskKind, DecidedBy, Outcome};

fn ask(kind: AskKind) -> AskDecider {
    AskDecider {
        kind,
        question: "Which?".to_owned(),
        context: "Because.".to_owned(),
        options: Vec::new(),
        recommendation: None,
        reason: None,
        document: None,
    }
}

#[test]
fn a_question_is_answered_by_the_stand_in() {
    let got = reply(&ask(AskKind::Question));
    assert_eq!(got.outcome, Outcome::Answered);
    assert_eq!(got.answer, ANSWER);
    assert_eq!(got.decided_by, DecidedBy::StandIn);
    assert_eq!(got.reasons, Vec::<String>::new());
}

#[test]
fn an_approval_is_approved_by_the_stand_in() {
    let got = reply(&ask(AskKind::Approval));
    assert_eq!(got.outcome, Outcome::Approved);
    assert_eq!(got.decided_by, DecidedBy::StandIn);
}
