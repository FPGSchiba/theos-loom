//! Tests of `next_steps`: one per row of spec P05 §5.3 and per arm of R-e.

mod epic;
mod holds;
mod row;
mod single;
mod slicing;
mod story;
mod turns;
mod two_places;

use uuid::Uuid;

use super::holds::{Hold, Places, StepKind};
use super::{Facts, ItemFacts, Mark, PrFact, PrState, RunFact, RunOutcome, SlicingMode, Step};
use crate::component::{ComponentStatus, RunPurpose};
use crate::decider::SlicingVerdict;
use crate::fault::Place;
use crate::kit::Role;
use crate::run::RunId;
use crate::state::{EpicStatus, ItemKind, ItemRef, ItemStatus, StoryStatus};

/// A run id that tests can name: `rid(1)`, `rid(2)`, ...
pub(super) fn rid(n: u128) -> RunId {
    RunId(Uuid::from_u128(n))
}

fn item_ref(kind: ItemKind, key: &str, epic: Option<&str>) -> ItemRef {
    ItemRef {
        project: "p".to_owned(),
        kind,
        key: key.to_owned(),
        component: "c".to_owned(),
        epic: epic.map(str::to_owned),
    }
}

fn blank(item: ItemRef) -> ItemFacts {
    ItemFacts {
        item,
        status: None,
        mark: Mark::Ready,
        changed: false,
        waits_for: Vec::new(),
        purpose: RunPurpose::Other,
        component: ComponentStatus::Active,
        repository: Ok("o/c".to_owned()),
        slicing: SlicingMode::Auto,
        intake: None,
        in_flight: false,
        stories_left_out: false,
        runs: Vec::new(),
        pr: None,
    }
}

/// A ready epic without a state.
pub(super) fn epic(key: &str) -> ItemFacts {
    blank(item_ref(ItemKind::Epic, key, None))
}

/// A ready story of epic `of`, without a state.
pub(super) fn story(key: &str, of: &str) -> ItemFacts {
    blank(item_ref(ItemKind::Story, key, Some(of)))
}

/// A ready backlog story (no epic), without a state.
pub(super) fn backlog(key: &str) -> ItemFacts {
    blank(item_ref(ItemKind::Story, key, None))
}

/// Builders over [`ItemFacts`], so each test reads as its row of the table.
pub(super) trait With: Sized {
    fn with(self, f: impl FnOnce(&mut ItemFacts)) -> Self;

    fn epic_at(self, status: EpicStatus) -> Self {
        self.with(|i| i.status = Some(ItemStatus::Epic(status)))
    }

    fn story_at(self, status: StoryStatus) -> Self {
        self.with(|i| i.status = Some(ItemStatus::Story(status)))
    }

    /// A run whose worker had begun; one that is over ended at 900.
    fn run(self, n: u128, role: Role, attempt: u8, outcome: RunOutcome) -> Self {
        self.with(|i| {
            let ended_at = (outcome != RunOutcome::Running).then_some(900);
            i.runs.push(RunFact {
                id: rid(n),
                role,
                attempt,
                outcome,
                ended_at,
                worked: true,
            });
        })
    }

    fn pr(self, number: u64, run: u128, state: PrState, verdict: Option<SlicingVerdict>) -> Self {
        self.with(|i| {
            i.pr = Some(PrFact {
                number,
                run: rid(run),
                state,
                verdict,
            });
        })
    }
}

impl With for ItemFacts {
    fn with(mut self, f: impl FnOnce(&mut ItemFacts)) -> Self {
        f(&mut self);
        self
    }
}

fn failed(note: &str) -> RunOutcome {
    RunOutcome::Failed {
        note: note.to_owned(),
    }
}

/// The project's repositories; the component `c` is in `o/c`.
pub(super) fn places() -> Places {
    Places {
        planning_repo: "o/planning".to_owned(),
        kit_repo: Some("o/kit".to_owned()),
    }
}

pub(super) fn repository(repo: &str) -> Place {
    Place::Repository {
        repo: repo.to_owned(),
    }
}

/// A hold after one failure.
pub(super) fn hold(place: Place, kind: StepKind, next_try: Option<i64>) -> Hold {
    Hold {
        id: 1,
        failures: 1,
        place,
        kind,
        what: "broken".to_owned(),
        since: 1,
        tries: 1,
        next_try,
        holds_back: Vec::new(),
    }
}

/// The facts of a pass: nothing running, `max_runs` 1, the time 1000, nothing held.
fn facts(items: Vec<ItemFacts>) -> Facts {
    Facts {
        items,
        running: 0,
        max_runs: 1,
        now: 1000,
        holds: Vec::new(),
        places: places(),
    }
}

fn steps(items: Vec<ItemFacts>) -> Vec<Step> {
    super::next_steps(&facts(items))
}
