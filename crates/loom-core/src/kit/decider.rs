//! The shape of the `ask_decider` tool: what a worker asks and what it gets back.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What kind of answer the worker needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum AskKind {
    /// A question to answer.
    Question,
    /// A document to approve.
    Approval,
}

/// One option the worker offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskOption {
    /// The option's label.
    pub label: String,
    /// What choosing it leads to.
    pub consequence: String,
}

/// A worker's call of `ask_decider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskDecider {
    /// Question or approval.
    pub kind: AskKind,
    /// The question, or what is to be approved.
    pub question: String,
    /// What the decider needs to know to decide.
    pub context: String,
    /// The options on offer.
    pub options: Vec<AskOption>,
    /// The label of the option the worker recommends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommendation: Option<String>,
    /// Why the worker recommends it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The document to approve, repo-relative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<String>,
}

/// How the decider settled a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Outcome {
    /// A question was answered.
    Answered,
    /// A document was approved.
    Approved,
    /// A document was sent back.
    Returned,
    /// The call went to a human.
    Escalated,
}

/// Who decided.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DecidedBy {
    /// The decider.
    Decider,
    /// A stand-in for the decider.
    StandIn,
    /// The human owner.
    Jann,
}

/// The decider's reply to an [`AskDecider`] call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeciderReply {
    /// How the call was settled.
    pub outcome: Outcome,
    /// The answer, or the reason for the outcome.
    pub answer: String,
    /// The reasons behind the decision.
    pub reasons: Vec<String>,
    /// Who decided.
    pub decided_by: DecidedBy,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decider_reply_reads_outcomes() {
        let json = r#"{"outcome":"escalated","answer":"a","reasons":[],"decided_by":"stand-in"}"#;
        let reply: DeciderReply = serde_json::from_str(json).unwrap();
        assert_eq!(reply.outcome, Outcome::Escalated);
        assert_eq!(reply.decided_by, DecidedBy::StandIn);
    }

    #[test]
    fn ask_reads_without_optional_fields() {
        let json = r#"{"kind":"question","question":"q","context":"c","options":[]}"#;
        let ask: AskDecider = serde_json::from_str(json).unwrap();
        assert_eq!(ask.kind, AskKind::Question);
        assert!(ask.document.is_none());
    }
}
