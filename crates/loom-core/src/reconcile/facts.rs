//! What the reconciler knows on one pass: plain facts, gathered by the `loom` crate.

use super::holds::{Hold, Places};
use crate::component::{ComponentStatus, RunPurpose};
use crate::decider::{IntakeVerdict, SlicingVerdict};
use crate::fault::Place;
use crate::kit::Role;
use crate::run::RunId;
use crate::state::{ItemRef, ItemStatus};

/// Everything one pass of the reconciler decides from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The project's epics and stories, as read from the planning repo now, with their states.
    pub items: Vec<ItemFacts>,
    /// How many runs are running now, across the project.
    pub running: usize,
    /// How many runs may run at once (R-d).
    pub max_runs: usize,
    /// The time of the pass, as a Unix timestamp in seconds.
    pub now: i64,
    /// What is held, and when each hold is tried again (spec P05 §11.3).
    pub holds: Vec<Hold>,
    /// The repositories that are the same for every item.
    pub places: Places,
}

/// The facts about one epic or story.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemFacts {
    /// The item.
    pub item: ItemRef,
    /// Its current state (P02); `None` when it has none yet.
    pub status: Option<ItemStatus>,
    /// A step of it was in progress when the pass began: these facts may be older than what the
    /// step does, so the pass decides nothing for it.
    pub in_flight: bool,
    /// Whether Loom may start work on it.
    pub mark: Mark,
    /// Its content differs from the last one seen (R-q). Loom's own slicing merge does not count.
    pub changed: bool,
    /// The keys it waits for: its `after` and `needs` that aren't `merged` yet (R-d); empty when
    /// it may start. Stories only.
    pub waits_for: Vec<String>,
    /// What its runs are for: `Compliance` for a story with `origin: compliance`, whose runs may
    /// start on a component paused only by drift (P06). A slicer is never compliance work.
    pub purpose: RunPurpose,
    /// The status of its component (P06).
    pub component: ComponentStatus,
    /// The repository of its component as `owner/name`, or why it has none.
    pub repository: Result<String, String>,
    /// How the epic is sliced (`component.toml`). Epics only.
    pub slicing: SlicingMode,
    /// The epic has stories that the poll left out because the planning repo has errors in them:
    /// it is not empty (no slicing), and it is not done. Epics only.
    pub stories_left_out: bool,
    /// The decider's intake verdict on the item's current content, `None` when there is none.
    /// Epics: given since the epic last moved to `intake`. Backlog stories: before they have a
    /// state.
    pub intake: Option<IntakeVerdict>,
    /// Its runs since it last moved to `queued` (stories) or `intake` (epics), oldest first.
    pub runs: Vec<RunFact>,
    /// A story's PR, or the PR of the epic's latest slicer run.
    pub pr: Option<PrFact>,
}

/// Whether Loom may start work on an item (its `loom` key and `status`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// `loom: ready`, its own or, for a story without a mark, its epic's.
    Ready,
    /// `loom: paused`, or no `loom` key anywhere: no new intake and no new run; running ones finish.
    Paused,
    /// `status: dropped`, or gone from the planning repo: as paused, and never queued.
    Dropped,
}

/// How an epic is sliced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SlicingMode {
    /// Loom merges the slicing PR once the decider approves.
    #[default]
    Auto,
    /// Jann merges the slicing PR.
    Review,
}

/// One run of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFact {
    /// The run.
    pub id: RunId,
    /// Its role.
    pub role: Role,
    /// Its attempt at the step: 1, or 2 for a retry. A restart that isn't counted keeps it.
    pub attempt: u8,
    /// How it ended, or that it runs.
    pub outcome: RunOutcome,
    /// When it ended, as Unix seconds; `None` while its record is open.
    pub ended_at: Option<i64>,
    /// Whether its worker had begun to work: the run cost something.
    pub worked: bool,
}

/// How a run ended (R-e).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    /// Running in this server.
    Running,
    /// Ended, and Loom's work on it is not done: it is not captured, or not judged, or its work is
    /// not kept yet (spec P05 §11.4). What it comes to is not known.
    Unsettled,
    /// Ended, and Loom's verdict passed.
    Passed,
    /// Failed: counts against the step's attempts.
    Failed {
        /// What went wrong.
        note: String,
    },
    /// Ended on the decider's `escalated` reply.
    Escalated,
    /// Ended without it being the story's failure; uses no retry.
    NotCounted {
        /// Why.
        why: NotCounted,
    },
}

/// Why a run's end isn't counted as a failure (R-e).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotCounted {
    /// The plan's rate limit was hit; no new run before `resets_at`.
    RateLimited {
        /// When the limit resets, as a Unix timestamp, when known.
        resets_at: Option<i64>,
    },
    /// The CLI's sign-in failed; no new run until the server restarts.
    AuthFailed,
    /// Loom stopped or crashed under the run.
    Interrupted,
    /// A fault of Loom's ended the run (spec P05 §11.6), not the worker's.
    Fault {
        /// Where it happened.
        place: Place,
    },
}

/// A pull request of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrFact {
    /// Its number.
    pub number: u64,
    /// The run it was opened for.
    pub run: RunId,
    /// Its state, as last read.
    pub state: PrState,
    /// The decider's verdict; slicing PRs only, `None` until reviewed.
    pub verdict: Option<SlicingVerdict>,
}

/// The state of a pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrState {
    /// Open.
    Open,
    /// Merged.
    Merged {
        /// The merge commit, when known.
        commit: Option<String>,
    },
    /// Closed without merging.
    Closed,
}
