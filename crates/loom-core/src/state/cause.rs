//! Who moved an item, and why.

use serde::{Deserialize, Serialize};

use crate::run::RunId;

/// Who asked for a move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Actor {
    /// Loom itself.
    Loom,
    /// The decider agent.
    Decider,
    /// Jann.
    Jann,
}

/// Why an item moved, with the references that explain it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Cause {
    /// The epic file was seen for the first time.
    EpicSeen {
        /// The commit it was seen in.
        commit: Option<String>,
    },
    /// The epic file changed.
    EpicChanged {
        /// The commit with the change.
        commit: Option<String>,
    },
    /// A backlog story was seen and taken in, its intake not accepted (it blocks next).
    StorySeen {
        /// The commit it was seen in.
        commit: Option<String>,
    },
    /// The epic's intake was accepted.
    IntakeAccepted,
    /// The slicing PR was merged.
    SlicingMerged {
        /// The PR number.
        pr: u64,
    },
    /// A run started.
    RunStarted {
        /// The run.
        run: RunId,
    },
    /// A run succeeded.
    RunSucceeded {
        /// The run.
        run: RunId,
    },
    /// A run failed.
    RunFailed {
        /// The run.
        run: RunId,
        /// What went wrong.
        note: String,
    },
    /// A PR was opened.
    PrOpened {
        /// The PR number.
        pr: u64,
    },
    /// A PR was merged.
    PrMerged {
        /// The PR number.
        pr: u64,
        /// The merge commit.
        commit: Option<String>,
    },
    /// The item got blocked.
    Blocked {
        /// The run that hit the block.
        run: Option<RunId>,
        /// What blocks it.
        note: String,
    },
    /// The item got unblocked.
    Unblocked {
        /// The decision record that unblocked it.
        decision: Option<String>,
        /// Why.
        note: String,
    },
    /// The item was restarted.
    Restarted {
        /// Why.
        note: String,
    },
    /// All the epic's stories were merged.
    StoriesMerged,
    /// A scripted move (tests and the crash script).
    Scripted {
        /// What the script did.
        note: String,
    },
}

#[cfg(test)]
mod tests {
    use super::{Actor, Cause};
    use crate::run::RunId;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    // AC: TU-02.1
    #[test]
    fn cause_json() -> TestResult {
        let run = RunId::new();
        let cause = Cause::RunFailed {
            run,
            note: "oops".to_owned(),
        };
        let json = serde_json::to_value(&cause)?;
        assert_eq!(
            json,
            serde_json::json!({"kind": "run-failed", "run": run.to_string(), "note": "oops"})
        );
        assert_eq!(serde_json::from_value::<Cause>(json)?, cause);
        assert_eq!(serde_json::to_string(&Actor::Decider)?, "\"decider\"");
        assert_eq!(
            serde_json::from_str::<Actor>("\"decider\"")?,
            Actor::Decider
        );
        Ok(())
    }
}
