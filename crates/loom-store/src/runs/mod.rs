//! Run records in PostgreSQL (spec P05 R-h, decisions 0029 and 0042): the run, its typed events,
//! the decider calls of its worker, and the pull requests of a story.
//!
//! The raw stream stays in P03's `run_stream_chunks`, keyed by the same run id.

mod decider_calls;
mod events;
mod prs;
mod record;

use loom_core::kit::{AskDecider, Brief, DeciderReply, Outcome};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use time::OffsetDateTime;

pub use prs::{PrRow, PrState};
pub use record::{NewRun, RateLimit, RunEnd, RunRow};

/// The repository a run works in, as it was when the run started. What follows its end (spec P05
/// §11.4) finds the run's data and pushes its work by this, whatever the configuration says by then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunRepo {
    /// The URL the run's clone was made from.
    pub url: String,
    /// The same repository as `owner/name`.
    pub slug: String,
    /// Its default branch.
    pub default_branch: String,
}

/// What a run was given: kept so the run can be explained afterwards (TU-05.5), and finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunInputs {
    /// The prompt.
    pub prompt: String,
    /// The brief.
    pub brief: Brief,
    /// Where it works.
    pub repo: RunRepo,
    /// The mounts: container path and sha256 of the content.
    pub mounts: Vec<(String, String)>,
    /// The files of the run's planning copy: path under the copy and sha256 of the file (TU-05.5:
    /// what the run could read, verified from its record). Empty for a slicer, which works in a
    /// clone of the planning repo instead.
    #[serde(default)]
    pub plan_files: Vec<(String, String)>,
}

/// One call of the worker's `ask_decider` tool, with its answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeciderCall {
    /// 1 for the run's first call, +1 per call.
    pub seq: i32,
    /// What the worker asked.
    pub ask: AskDecider,
    /// The decider's reply, when it answered.
    pub reply: Option<DeciderReply>,
    /// Why there is no reply.
    pub error: Option<String>,
    /// The story the call is about (its item key); an approval counts only for its own story.
    pub story: String,
    /// The sha-256 (lower-case hex) Loom itself computed of `document`; set for approvals.
    pub document_sha256: Option<String>,
    /// The bytes of the document the worker asked to have approved, as the shim sent them.
    pub document: Option<Vec<u8>>,
    /// The latest builder-check answer the shim sent: the worker's claim, never proof.
    pub builder_check: Option<String>,
    /// When the call came.
    pub at: OffsetDateTime,
    /// Whether the decider could not answer it (spec P05 §11.4): Loom's fault, not the worker's.
    pub unanswered: bool,
}

impl DeciderCall {
    /// Whether the decider escalated this call to a human.
    #[must_use]
    pub fn escalated(&self) -> bool {
        self.reply
            .as_ref()
            .is_some_and(|r| r.outcome == Outcome::Escalated)
    }
}

#[cfg(test)]
mod tests {
    use loom_core::kit::{AskDecider, AskKind, DecidedBy, DeciderReply, Outcome};
    use time::OffsetDateTime;

    use super::DeciderCall;

    fn call(reply: Option<Outcome>) -> DeciderCall {
        DeciderCall {
            seq: 1,
            ask: AskDecider {
                kind: AskKind::Question,
                question: "q".into(),
                context: "c".into(),
                options: vec![],
                recommendation: None,
                reason: None,
                document: None,
            },
            reply: reply.map(|outcome| DeciderReply {
                outcome,
                answer: "a".into(),
                reasons: vec![],
                decided_by: DecidedBy::StandIn,
            }),
            error: None,
            story: "ED-1".into(),
            document_sha256: None,
            document: None,
            builder_check: None,
            at: OffsetDateTime::UNIX_EPOCH,
            unanswered: false,
        }
    }

    #[test]
    fn only_an_escalated_reply_is_an_escalation() {
        assert!(call(Some(Outcome::Escalated)).escalated());
        assert!(!call(Some(Outcome::Answered)).escalated());
        assert!(!call(None).escalated());
    }
}

/// The run records on PostgreSQL.
#[derive(Debug, Clone)]
pub struct RunStore {
    pool: PgPool,
}

impl RunStore {
    /// A store on `pool`; the migrations must have run.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }
}
