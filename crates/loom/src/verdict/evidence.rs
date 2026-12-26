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

/// An approval of a document's content: the decider approved the bytes of `document` whose
/// sha-256 is `sha256`. It holds while the document at `HEAD` hashes to the same value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Approval {
    /// The document, repo-relative.
    pub document: String,
    /// The sha-256 (lower-case hex) of the approved bytes. In [`Evidence::from_calls`] it is the
    /// one Loom computed itself; in [`Evidence::from_log`] (the container's nudge) the shim's.
    pub sha256: String,
}

/// The decider's part in a run.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Evidence {
    /// The questions the decider replied to.
    pub answered: usize,
    /// The documents it approved.
    pub approvals: Vec<Approval>,
}

/// One call as the evidence reads it: the ask, its reply, whether it failed, the document's hash.
type Call<'a> = (
    &'a AskDecider,
    Option<&'a DeciderReply>,
    bool,
    Option<&'a str>,
);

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
                entry.document_sha256.as_deref(),
            )
        })))
    }

    /// The evidence of a run's recorded calls, those about `story` (a call of another story
    /// counts for nothing; the caller passes the calls of one run). An approval counts with the
    /// hash Loom computed of the bytes it was given. The builder-check answers stored with the
    /// calls are the worker's claims and are not evidence.
    #[must_use]
    pub fn from_calls(story: &str, calls: &[DeciderCall]) -> Self {
        Self::collect(calls.iter().filter(|c| c.story == story).map(|c| {
            (
                &c.ask,
                c.reply.as_ref(),
                c.error.is_some(),
                c.document_sha256.as_deref(),
            )
        }))
    }

    fn collect<'a>(calls: impl Iterator<Item = Call<'a>>) -> Self {
        let mut evidence = Self::default();
        for (ask, reply, failed, sha256) in calls {
            let Some(reply) = reply.filter(|_| !failed) else {
                continue;
            };
            match ask.kind {
                AskKind::Question => evidence.answered += 1,
                AskKind::Approval if reply.outcome == Outcome::Approved => {
                    if let (Some(document), Some(sha256)) = (&ask.document, sha256) {
                        evidence.approvals.push(Approval {
                            document: document.clone(),
                            sha256: sha256.to_owned(),
                        });
                    }
                }
                AskKind::Approval => {}
            }
        }
        evidence
    }
}
