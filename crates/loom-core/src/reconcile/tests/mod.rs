//! Tests of `next_steps`: one per row of spec P05 §5.3 and per arm of R-e.

mod epic;
mod single;
mod slicing;
mod story;

use uuid::Uuid;

use super::{Facts, ItemFacts, Mark, PrFact, PrState, RunFact, RunOutcome, SlicingMode, Step};
use crate::component::{ComponentStatus, RunPurpose};
use crate::decider::SlicingVerdict;
use crate::kit::Role;
use crate::run::RunId;
use crate::state::{EpicStatus, ItemKind, ItemRef, ItemStatus, StoryStatus};

/// A run id that tests can name: `rid(1)`, `rid(2)`, ...
fn rid(n: u128) -> RunId {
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
        slicing: SlicingMode::Auto,
        intake: None,
        in_flight: false,
        stories_left_out: false,
        runs: Vec::new(),
        pr: None,
    }
}

/// A ready epic without a state.
fn epic(key: &str) -> ItemFacts {
    blank(item_ref(ItemKind::Epic, key, None))
}

/// A ready story of epic `of`, without a state.
fn story(key: &str, of: &str) -> ItemFacts {
    blank(item_ref(ItemKind::Story, key, Some(of)))
}

/// A ready backlog story (no epic), without a state.
fn backlog(key: &str) -> ItemFacts {
    blank(item_ref(ItemKind::Story, key, None))
}

/// Builders over [`ItemFacts`], so each test reads as its row of the table.
trait With: Sized {
    fn with(self, f: impl FnOnce(&mut ItemFacts)) -> Self;

    fn epic_at(self, status: EpicStatus) -> Self {
        self.with(|i| i.status = Some(ItemStatus::Epic(status)))
    }

    fn story_at(self, status: StoryStatus) -> Self {
        self.with(|i| i.status = Some(ItemStatus::Story(status)))
    }

    fn run(self, n: u128, role: Role, attempt: u8, outcome: RunOutcome) -> Self {
        self.with(|i| {
            i.runs.push(RunFact {
                id: rid(n),
                role,
                attempt,
                outcome,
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

/// The facts of a pass: nothing running, `max_runs` 1, the time 1000, sign-in fine.
fn facts(items: Vec<ItemFacts>) -> Facts {
    Facts {
        items,
        running: 0,
        max_runs: 1,
        now: 1000,
        auth_failed: false,
        rate_limited_until: None,
    }
}

fn steps(items: Vec<ItemFacts>) -> Vec<Step> {
    super::next_steps(&facts(items))
}
