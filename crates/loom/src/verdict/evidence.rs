//! What a run's decider calls prove: how many questions were answered and which documents were
//! approved when (spec R-l, R-v).
//!
//! Inside the container the calls are the clone's ask-decider log ([`Evidence::from_log`]); Loom's
//! driver has them in PostgreSQL ([`Evidence::from_calls`]). Both read the same way: a call counts
//! only with a reply, and a call with an error never counts.

use std::path::Path;

use loom_core::kit::{AskDecider, AskKind, DeciderReply, Outcome};
use loom_run::check::CheckError;
use loom_run::decider_log;
use loom_store::runs::DeciderCall;

/// An approval of a document: the decider approved `document` when the clone was at `head`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    /// The document, repo-relative.
    pub document: String,
    /// The clone's commit when the approval came; empty when it is not known.
    pub head: String,
}

/// The decider's part in a run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Evidence {
    /// The questions the decider replied to.
    pub answered: usize,
    /// The documents it approved.
    pub approvals: Vec<Approval>,
}

/// One call as the evidence reads it: the ask, its reply, whether it failed, the head.
type Call<'a> = (&'a AskDecider, Option<&'a DeciderReply>, bool, &'a str);

impl Evidence {
    /// The evidence of the clone's ask-decider log; no log is no evidence.
    ///
    /// # Errors
    /// [`CheckError::DeciderLog`] when the log cannot be read.
    pub fn from_log(work: &Path) -> Result<Self, CheckError> {
        let entries = decider_log::read(work).map_err(CheckError::DeciderLog)?;
        Ok(Self::collect(entries.iter().map(|entry| {
            (
                &entry.ask,
                entry.reply.as_ref(),
                entry.error.is_some(),
                entry.head.as_str(),
            )
        })))
    }

    /// The evidence of a run's recorded calls.
    #[must_use]
    pub fn from_calls(calls: &[DeciderCall]) -> Self {
        Self::collect(
            calls
                .iter()
                .map(|c| (&c.ask, c.reply.as_ref(), c.error.is_some(), c.head.as_str())),
        )
    }

    fn collect<'a>(calls: impl Iterator<Item = Call<'a>>) -> Self {
        let mut evidence = Self::default();
        for (ask, reply, failed, head) in calls {
            let Some(reply) = reply.filter(|_| !failed) else {
                continue;
            };
            match ask.kind {
                AskKind::Question => evidence.answered += 1,
                AskKind::Approval if reply.outcome == Outcome::Approved => {
                    if let Some(document) = &ask.document {
                        evidence.approvals.push(Approval {
                            document: document.clone(),
                            head: head.to_owned(),
                        });
                    }
                }
                AskKind::Approval => {}
            }
        }
        evidence
    }
}
