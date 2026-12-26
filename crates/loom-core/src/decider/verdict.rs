//! The decider's verdicts on an intake and on a slicing pull request.

use serde::{Deserialize, Serialize};

/// The verdict on an epic or story taken in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "kebab-case")]
pub enum IntakeVerdict {
    /// Good to go.
    Accepted,
    /// Good to go, with notes for the worker.
    AcceptedWithNotes {
        /// The notes.
        notes: String,
    },
    /// Not yet: these questions need answers.
    Questions {
        /// The questions.
        questions: Vec<String>,
    },
    /// A human has to look at it.
    Escalated {
        /// Why.
        reason: String,
    },
}

/// The verdict on a slicing pull request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "kebab-case")]
pub enum SlicingVerdict {
    /// The slicing may merge.
    Approved,
    /// The slicing goes back, with reasons.
    Returned {
        /// The reasons.
        reasons: Vec<String>,
    },
    /// A human has to look at it.
    Escalated {
        /// Why.
        reason: String,
    },
}
