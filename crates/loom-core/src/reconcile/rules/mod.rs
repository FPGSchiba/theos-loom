//! The rules of §5.3: a `match` per item kind and state, over one pass.

mod epic;
mod slicing;
mod story;

use super::Decision;
use super::facts::{Facts, ItemFacts, Mark};
use super::step::Step;
use crate::component::may_start;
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
        auth_failed: facts.auth_failed,
        rate_limited: facts
            .rate_limited_until
            .is_some_and(|until| facts.now < until),
        items,
        steps: Vec::new(),
        slicer_started: None,
        waiting: Vec::new(),
    };
    for i in 0..pass.items.len() {
        let item = pass.items[i];
        if item.in_flight {
            continue;
        }
        match item.item.kind {
            ItemKind::Epic => epic::steps(&mut pass, item),
            ItemKind::Story => story::steps(&mut pass, item),
        }
    }
    Decision {
        steps: pass.steps,
        waiting: pass.waiting,
    }
}

/// One pass: the steps so far and the run slots left.
struct Pass<'a> {
    /// Runs that may still start in this pass (`max_runs` less the running ones and the starts).
    slots: usize,
    now: i64,
    auth_failed: bool,
    /// The account's rate limit has not reset yet: no run starts (R-e).
    rate_limited: bool,
    /// Every item, ordered by key.
    items: Vec<&'a ItemFacts>,
    steps: Vec<Step>,
    /// The key of the epic whose slicer this pass starts.
    slicer_started: Option<String>,
    waiting: Vec<Waiting>,
}

impl<'a> Pass<'a> {
    fn push(&mut self, step: Step) {
        self.steps.push(step);
    }

    /// Adds a step that starts a run (`StartRun`, `Retry`) when the item is ready, sign-in
    /// works, the account's rate limit has reset, a slot is free and the component may start a
    /// run of the item's purpose (R-d, R-e). Returns whether it did.
    fn start(&mut self, item: &ItemFacts, step: Step) -> bool {
        let starts = item.mark == Mark::Ready
            && !self.auth_failed
            && !self.rate_limited
            && self.slots > 0
            && may_start(&item.component, item.purpose);
        if starts {
            self.slots -= 1;
            self.steps.push(step);
        }
        starts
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
            self.push(Step::Move {
                item: story.item.clone(),
                to: Target::Story(StoryState::Queued),
                cause: cause.clone(),
            });
        }
    }
}
