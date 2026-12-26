//! What the verdict found: a typed report, stored as the run's `verdict` and shown by
//! `loom kit check`.

use loom_store::runs::RunRow;
use serde::{Deserialize, Serialize};

/// Which part of the verdict found a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Check {
    /// P04's check of the role (files, push, pull request, dispatches, decisions).
    Role,
    /// P06's R4: every criterion of the story is tagged in the tests.
    R4,
    /// P06's R8: Conventional Commits, and the trailers of the story and the run.
    R8,
    /// The decider's approvals of the design and the plan (R-v).
    Approvals,
    /// The capture of the run's clone failed (`capture: <what>`): it could not be captured, or
    /// its bundle was refused.
    Capture,
}

/// One thing the worker left undone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    /// The part of the verdict that found it.
    pub check: Check,
    /// What is missing or wrong, in plain words.
    pub what: String,
}

impl Finding {
    pub(crate) fn new(check: Check, what: impl Into<String>) -> Self {
        Self {
            check,
            what: what.into(),
        }
    }
}

/// The verdict of a run.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Report {
    /// Everything undone; the run passes when this is empty.
    pub failures: Vec<Finding>,
    /// Lines worth showing whether or not the run passes.
    #[serde(default)]
    pub notes: Vec<String>,
}

impl Report {
    /// The verdict stored with a run; `None` when it has none, or one this Loom does not read.
    #[must_use]
    pub fn stored(run: &RunRow) -> Option<Self> {
        serde_json::from_value(run.verdict.clone()?)
            .inspect_err(
                |error| tracing::warn!(run = %run.id, %error, "the stored verdict does not read"),
            )
            .ok()
    }

    /// Whether the verdict stored with a run found nothing undone: the one reading of "the run
    /// passed".
    #[must_use]
    pub fn stored_passed(run: &RunRow) -> bool {
        Self::stored(run).is_some_and(|report| report.passed())
    }

    /// Whether nothing is undone.
    #[must_use]
    pub fn passed(&self) -> bool {
        self.failures.is_empty()
    }
}
