//! The rules of §5.3: a `match` per item kind and state, over one pass.

mod epic;
mod slicing;
mod story;

use super::Decision;
use super::facts::{Facts, ItemFacts, Mark, RunFact, RunOutcome};
use super::holds::{Findings, Gate, Leave, Places, StepKind, item_place, may_need, needs};
use super::row::Rest;
use super::step::Step;
use crate::component::may_start;
use crate::fault::Place;
use crate::state::{Cause, ItemKind, ItemRef, StoryState, Target};

pub use slicing::{SlicingHolder, Waiting};

/// The next steps of every item that has no step in progress, items ordered by key.
pub(super) fn decide(facts: &Facts) -> Decision {
    let mut items: Vec<&ItemFacts> = facts.items.iter().collect();
    items.sort_by(|a, b| {
        (&a.item.key, a.item.kind == ItemKind::Story)
            .cmp(&(&b.item.key, b.item.kind == ItemKind::Story))
    });
    let mut pass = Pass {
        slots: facts.max_runs.saturating_sub(facts.running),
        now: facts.now,
        gate: Gate::new(&facts.holds, facts.now),
        places: &facts.places,
        items,
        steps: Vec::new(),
        slicer_started: None,
        waiting: Vec::new(),
        later: Vec::new(),
    };
    for i in 0..pass.items.len() {
        let item = pass.items[i];
        let running = |r: &RunFact| r.outcome == RunOutcome::Running;
        if item.in_flight || item.runs.last().is_some_and(running) {
            pass.gate.busy(&may_need(item, &facts.places));
        }
        if item.in_flight {
            continue;
        }
        match item.item.kind {
            ItemKind::Epic => epic::steps(&mut pass, item),
            ItemKind::Story => story::steps(&mut pass, item),
        }
    }
    let Findings { tried, held, over } = pass.gate.findings();
    Decision {
        steps: pass.steps,
        waiting: pass.waiting,
        later: pass.later,
        tried,
        held,
        over,
    }
}

/// Whether a run of the item may start at all: Loom may work on it, and its component may start a run
/// of its purpose.
fn may_run(item: &ItemFacts) -> bool {
    item.mark == Mark::Ready && may_start(&item.component, item.purpose)
}

/// An item whose next run waits, because Loom ended its last ones in a row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Later {
    /// The item.
    pub item: ItemRef,
    /// Until when no run of it starts, as Unix seconds.
    pub until: i64,
    /// Why.
    pub what: String,
}

/// One pass: the steps so far and the run slots left.
struct Pass<'a> {
    /// Runs that may still start in this pass (`max_runs` less the running ones and the starts).
    slots: usize,
    now: i64,
    /// What is held, and what this pass tries.
    gate: Gate<'a>,
    places: &'a Places,
    /// Every item, ordered by key.
    items: Vec<&'a ItemFacts>,
    steps: Vec<Step>,
    /// The key of the epic whose slicer this pass starts.
    slicer_started: Option<String>,
    waiting: Vec<Waiting>,
    later: Vec<Later>,
}

impl<'a> Pass<'a> {
    /// Adds a step of `item`, unless a hold stops it.
    fn push(&mut self, item: &ItemFacts, step: Step) {
        if let Some(leave) = self.leave(item, &step) {
            self.go(leave, step);
        }
    }

    /// Adds a step that starts a run (`StartRun`, `Retry`) when the item may start one (R-d), no
    /// hold stops it and a slot is free. Returns whether it did.
    fn start(&mut self, item: &ItemFacts, step: Step) -> bool {
        if !may_run(item) {
            return false;
        }
        let Some(leave) = self.leave(item, &step) else {
            return false;
        };
        if self.slots == 0 {
            return false;
        }
        self.slots -= 1;
        self.go(leave, step);
        true
    }

    /// The one way past the holds (spec P05 §11.3): what the step tries, or `None` when it is held.
    /// A step that needs only the database has no kind, and nothing stops it.
    fn leave(&mut self, item: &ItemFacts, step: &Step) -> Option<Leave> {
        match step.kind() {
            Some(kind) => {
                let needed = needs(step, item, self.places);
                self.gate.ask(kind, &needed, &item.item.key)
            }
            None => Some(Leave::default()),
        }
    }

    fn go(&mut self, leave: Leave, step: Step) {
        self.gate.goes(leave);
        self.steps.push(step);
    }

    /// The item starts its run again once the account's limit resets: a try of the account's hold
    /// is still to come.
    fn limited(&mut self, item: &ItemFacts) {
        if may_run(item) {
            self.waits_at(Place::Claude, item);
        }
    }

    /// The item rests until a time of its own. That is its own hold's next try, and no other's: a
    /// hold elsewhere would wait up to a day for it.
    fn resting(&mut self, item: &ItemFacts, rest: Rest) {
        if may_run(item) {
            self.waits_at(item_place(item), item);
            self.later.push(Later {
                item: item.item.clone(),
                until: rest.until,
                what: rest.what,
            });
        }
    }

    /// Tells the gate that a start of `item` is still to come, and waits at `place` only. None goes
    /// now, so the leave is not used.
    fn waits_at(&mut self, place: Place, item: &ItemFacts) {
        let _unused = self.gate.ask(StepKind::Start, &[place], &item.item.key);
    }

    /// Adds a step that starts a slicer, as [`Pass::start`] does, unless another epic's slicing is
    /// out: then the epic waits for it.
    fn start_slicer(&mut self, epic: &ItemFacts, step: Step) {
        let holder = slicing::holder(&self.items, &epic.item).or_else(|| {
            let epic = self.slicer_started.clone()?;
            Some(SlicingHolder { epic, pr: None })
        });
        match holder {
            Some(holder) if epic.mark == Mark::Ready => self.waiting.push(Waiting {
                epic: epic.item.clone(),
                holder,
            }),
            Some(_) => {}
            None => {
                if self.start(epic, step) {
                    self.slicer_started = Some(epic.item.key.clone());
                }
            }
        }
    }

    /// The stories of `epic`, ordered by key, without the dropped ones.
    fn stories_of(&self, epic: &ItemRef) -> Vec<&'a ItemFacts> {
        self.items
            .iter()
            .copied()
            .filter(|s| {
                s.item.kind == ItemKind::Story
                    && s.item.project == epic.project
                    && s.item.epic.as_deref() == Some(epic.key.as_str())
                    && s.mark != Mark::Dropped
            })
            .collect()
    }

    /// The stories of `epic` that have no state yet and no step in progress.
    fn new_stories(&self, epic: &ItemRef) -> Vec<&'a ItemFacts> {
        let mut stories = self.stories_of(epic);
        stories.retain(|s| s.status.is_none() && !s.in_flight);
        stories
    }

    /// Queues the stories of `epic` that have no state yet; stories in the loop keep theirs.
    fn queue_new_stories(&mut self, epic: &ItemRef, cause: &Cause) {
        for story in self.new_stories(epic) {
            self.push(
                story,
                Step::Move {
                    item: story.item.clone(),
                    to: Target::Story(StoryState::Queued),
                    cause: cause.clone(),
                },
            );
        }
    }
}
