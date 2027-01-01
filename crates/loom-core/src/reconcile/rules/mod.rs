//! The rules of §5.3: a `match` per item kind and state, over one pass.

mod epic;
mod slicing;
mod story;
mod turns;

use super::Decision;
use super::facts::{Facts, ItemFacts, Mark};
use super::step::Step;
use crate::component::may_start;
use crate::state::{Cause, ItemKind, ItemRef, StoryState, Target};
use turns::{Turn, Wish};

pub use slicing::{SlicingHolder, Waiting};

/// The next steps of every item that has no step in progress. Items go by key; only the step that
/// tries a hold may come before its turn.
pub(super) fn decide(facts: &Facts) -> Decision {
    let mut items: Vec<&ItemFacts> = facts.items.iter().collect();
    items.sort_by(|a, b| {
        (&a.item.key, a.item.kind == ItemKind::Story)
            .cmp(&(&b.item.key, b.item.kind == ItemKind::Story))
    });
    let mut pass = Pass {
        now: facts.now,
        items: &items,
        wishes: Vec::new(),
    };
    let mut turns = Vec::new();
    for item in items.iter().copied().filter(|item| !item.in_flight) {
        match item.item.kind {
            ItemKind::Epic => epic::steps(&mut pass, item),
            ItemKind::Story => story::steps(&mut pass, item),
        }
        turns.push(Turn {
            item,
            wishes: std::mem::take(&mut pass.wishes),
        });
    }
    turns::take(facts, &items, turns)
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

/// What the rules know of a pass, and what they ask for the item they are at. They do not know what
/// is held: [`turns`] decides what goes.
struct Pass<'a, 'i> {
    now: i64,
    /// Every item, ordered by key.
    items: &'i [&'a ItemFacts],
    wishes: Vec<Wish>,
}

impl<'a> Pass<'a, '_> {
    fn wish(&mut self, wish: Wish) {
        self.wishes.push(wish);
    }

    fn push(&mut self, step: Step) {
        self.wish(Wish::Step(step));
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
