//! What the reconciler asks the `loom` crate to do; each step has its own module there.

use super::holds::StepKind;
use crate::kit::Role;
use crate::run::RunId;
use crate::state::{Cause, ItemRef, Target};

/// One step of the loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Move the epic to `intake` unless it is there, and ask `Decider::intake_epic`.
    IntakeEpic {
        /// The epic.
        epic: ItemRef,
    },
    /// Ask `Decider::intake_story` about a backlog story.
    IntakeStory {
        /// The story.
        story: ItemRef,
    },
    /// Move the item to its role's working state unless it is there, and start a run.
    StartRun {
        /// The story, or the epic for a slicer.
        item: ItemRef,
        /// The run's role.
        role: Role,
        /// The run's attempt.
        attempt: u8,
    },
    /// What is missing between the end of a run and its verdict (spec P05 §11.4): capture its clone
    /// and judge it. Also of a run that Loom ended, when its work is to be kept.
    Settle {
        /// The item.
        item: ItemRef,
        /// The run.
        run: RunId,
    },
    /// Loom's work after a run that passed or escalated: push a refiner's branch (R-g) and move
    /// the story to `refined`, or, when it escalated, push it as the checkpoint and move the story
    /// to `blocked`; the PR body and `in-review` for an implementer (R-n); open the slicing PR for
    /// a slicer (R-o).
    Finish {
        /// The item.
        item: ItemRef,
        /// The run.
        run: RunId,
    },
    /// Start the role's next attempt from a clean worktree after `failed` (R-f): a failed run, or
    /// a slicer run whose PR was returned or closed. An open PR of `failed` is closed first.
    Retry {
        /// The item.
        item: ItemRef,
        /// The role.
        role: Role,
        /// The run it follows.
        failed: RunId,
    },
    /// Move the item to `blocked`, naming the runs and why. A story without a state (a backlog
    /// story whose intake was not accepted, R-w) is queued first.
    Block {
        /// The item.
        item: ItemRef,
        /// The runs that led there, oldest first.
        runs: Vec<RunId>,
        /// Why.
        note: String,
    },
    /// Ask `Decider::review_slicing` about the epic's slicing PR.
    ReviewSlicing {
        /// The epic.
        epic: ItemRef,
        /// The PR.
        pr: u64,
    },
    /// Merge the approved slicing PR (`slicing = auto`).
    MergeSlicing {
        /// The epic.
        epic: ItemRef,
        /// The PR.
        pr: u64,
    },
    /// Read the PR's state from GitHub and record it: a story's PR (R-p), or an epic's slicing PR
    /// that waits for Jann (`slicing = review`).
    PollPr {
        /// The story, or the epic for its slicing PR.
        item: ItemRef,
        /// The PR.
        pr: u64,
    },
    /// Move an item through `StateStore::apply`.
    Move {
        /// The item.
        item: ItemRef,
        /// The state to move to.
        to: Target,
        /// Why.
        cause: Cause,
    },
}

impl Step {
    /// The step's kind, for holds; `None` for a step that needs only the database.
    #[must_use]
    pub fn kind(&self) -> Option<StepKind> {
        match self {
            Self::IntakeEpic { .. } | Self::IntakeStory { .. } => Some(StepKind::Intake),
            Self::StartRun { .. } | Self::Retry { .. } => Some(StepKind::Start),
            Self::Settle { .. } => Some(StepKind::Settle),
            Self::Finish { .. } => Some(StepKind::Finish),
            Self::ReviewSlicing { .. } | Self::MergeSlicing { .. } => Some(StepKind::SlicingPr),
            Self::PollPr { .. } => Some(StepKind::PrState),
            Self::Block { .. } | Self::Move { .. } => None,
        }
    }
}
