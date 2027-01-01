//! Who takes a due try first (spec P05 §11.3), over several passes: a place that works again is
//! found out, whatever else is still broken.

use super::{With, facts, hold, story};
use crate::fault::Place;
use crate::kit::Role;
use crate::reconcile::holds::{Hold, StepKind, gap, needs};
use crate::reconcile::{Facts, ItemFacts, RunOutcome, Step, decide};
use crate::state::{ItemKind, StoryStatus};

/// The poll interval, and the time between two passes.
const POLL: i64 = 60;

/// How many passes the longest gap lasts.
const CAP: usize = 15;

/// Moves the next try of `hold` on, as the reconciler does before a try and after a failure.
fn move_on(hold: &mut Hold, now: i64) {
    let wait = i64::try_from(gap(hold.tries, 60)).unwrap();
    hold.next_try = Some(now + wait);
}

fn component(id: &str) -> Place {
    Place::Component {
        component: id.to_owned(),
    }
}

fn own(key: &str) -> Place {
    Place::Item {
        kind: ItemKind::Story,
        key: key.to_owned(),
    }
}

/// A queued story of `component`, whose repository is its own.
fn queued(key: &str, component: &str) -> ItemFacts {
    story(key, "E").story_at(StoryStatus::Queued).with(|i| {
        i.item.component = component.to_owned();
        i.repository = Ok(format!("o/{component}"));
    })
}

/// A loop whose places are broken or work: what the steps of a pass find is written to the holds as
/// the reconciler does it.
struct World {
    facts: Facts,
    broken: Vec<Place>,
}

impl World {
    /// Every place of `held` has a `Start` hold that is due now.
    fn new(items: Vec<ItemFacts>, held: &[Place], broken: &[Place]) -> Self {
        let due = |place: &Place| Hold {
            tries: 5,
            ..hold(place.clone(), StepKind::Start, Some(1000))
        };
        Self {
            facts: Facts {
                max_runs: 10,
                holds: held.iter().map(due).collect(),
                ..facts(items)
            },
            broken: broken.to_vec(),
        }
    }

    /// One pass, and what becomes of its starts.
    fn pass(&mut self) {
        let decision = decide(&self.facts);
        for hold in &mut self.facts.holds {
            if decision.tried.contains(&(hold.place.clone(), hold.kind)) {
                move_on(hold, self.facts.now);
            }
        }
        for step in &decision.steps {
            self.start(step);
        }
        self.facts.now += POLL;
    }

    /// A start fails at the first broken place; the narrow ones come before the host.
    fn start(&mut self, step: &Step) {
        let Step::StartRun { item, .. } = step else {
            panic!("{step:?}");
        };
        let of = |i: &ItemFacts| i.item == *item;
        let at = self.facts.items.iter().position(of).unwrap();
        let mut needed = needs(step, &self.facts.items[at], &self.facts.places);
        needed.sort_by_key(|p| matches!(p, Place::Host | Place::Claude));
        if let Some(failed) = needed.iter().find(|p| self.broken.contains(p)) {
            self.fail(&failed.clone());
            return;
        }
        self.facts.holds.retain(|h| !needed.contains(&h.place));
        let started = self.facts.items[at].clone();
        self.facts.items[at] =
            started
                .story_at(StoryStatus::Refining)
                .run(1, Role::Refiner, 1, RunOutcome::Running);
    }

    fn fail(&mut self, place: &Place) {
        let holds = &mut self.facts.holds;
        if !holds.iter().any(|h| h.place == *place) {
            let mut new = hold(place.clone(), StepKind::Start, None);
            new.tries = 0;
            holds.push(new);
        }
        for failed in holds.iter_mut().filter(|h| h.place == *place) {
            failed.tries += 1;
            move_on(failed, self.facts.now);
        }
    }

    /// The passes of `gaps` longest gaps.
    fn passes(&mut self, gaps: usize) {
        for _ in 0..gaps * CAP {
            self.pass();
        }
    }

    fn started(&self, key: &str) -> bool {
        let of = |i: &&ItemFacts| i.item.key == key;
        let item = self.facts.items.iter().find(of).unwrap();
        !item.runs.is_empty()
    }

    fn held(&self, place: &Place) -> bool {
        self.facts.holds.iter().any(|h| h.place == *place)
    }
}

// AC: TU-05.4, TU-05.1
#[test]
fn a_host_that_is_back_is_found_out_behind_a_broken_component() {
    for (bad, good) in [("S1", "S2"), ("S2", "S1")] {
        let mut world = World::new(
            vec![queued(bad, "a"), queued(good, "b")],
            &[component("a"), Place::Host],
            &[component("a")],
        );
        world.passes(3);
        assert!(world.started(good), "{good} waits behind {bad}");
        assert!(!world.held(&Place::Host));
        assert!(world.held(&component("a")) && !world.started(bad));
    }
}

// AC: TU-05.4
#[test]
fn a_host_that_is_back_is_found_out_behind_an_item_that_cannot_start() {
    for (bad, good) in [("S1", "S2"), ("S2", "S1")] {
        let mut world = World::new(
            vec![queued(bad, "a"), queued(good, "a")],
            &[own(bad), Place::Host],
            &[own(bad)],
        );
        world.passes(3);
        assert!(world.started(good), "{good} waits behind {bad}");
        assert!(!world.held(&Place::Host));
        assert!(world.held(&own(bad)) && !world.started(bad));
    }
}

// AC: TU-05.4
#[test]
fn an_item_with_a_hold_of_its_own_tries_when_nobody_else_can() {
    let mut world = World::new(
        vec![queued("S1", "a")],
        &[component("a"), Place::Host],
        &[component("a")],
    );
    let got = decide(&world.facts);
    assert_eq!(got.steps.len(), 1);
    assert_eq!(got.tried.len(), 2);
    world.passes(2);
    assert!(!world.started("S1"));
    world.broken.clear();
    world.passes(1);
    assert!(world.started("S1"));
}

// While the host is broken, nobody gets further; then the component has its turn.
// AC: TU-05.4
#[test]
fn a_broken_component_is_tried_again_once_the_host_is_back() {
    let mut world = World::new(
        vec![queued("S1", "a"), queued("S2", "b")],
        &[component("a"), Place::Host],
        &[component("a"), Place::Host],
    );
    world.passes(5);
    assert!(!world.started("S1") && !world.started("S2"));
    // Both are repaired at once: the preference for the other story does not starve this one.
    world.broken.clear();
    world.passes(2);
    assert!(world.started("S1") && world.started("S2"));
}

// Each carries a hold of its own besides the host's, and only one of those places is repaired: they
// take turns. It does not matter who carries more.
// AC: TU-05.4
#[test]
fn stories_that_each_carry_a_hold_of_their_own_take_turns() {
    for (bad, good) in [("S1", "S2"), ("S2", "S1")] {
        for good_holds in [vec![component("b")], vec![component("b"), own(good)]] {
            let mut held = vec![component("a"), Place::Host];
            held.extend(good_holds);
            let mut world = World::new(
                vec![queued(bad, "a"), queued(good, "b")],
                &held,
                &[component("a")],
            );
            world.passes(3);
            assert!(world.started(good), "{good} waits behind {bad}: {held:?}");
            assert!(!world.started(bad));
        }
    }
}

// The story that is preferred breaks at a place of its own: it is no better any more.
// AC: TU-05.4
#[test]
fn a_preferred_story_that_fails_for_itself_gives_way() {
    let mut world = World::new(
        vec![queued("S1", "a"), queued("S2", "b")],
        &[component("a"), Place::Host],
        &[component("b")],
    );
    world.passes(4);
    assert!(world.started("S1"), "its component works");
    assert!(!world.started("S2"));
}

// Three stories, each with holds on its component, on itself, on both or on none, which still are
// broken or work again: whoever needs nothing broken starts, whatever the others carry.
// AC: TU-05.4, TU-05.1
#[test]
fn no_story_whose_places_work_waits_for_ever() {
    // Which of its two places are held, and which of those are still broken.
    let states = [
        (false, false, false, false),
        (true, false, false, false),
        (true, false, true, false),
        (false, true, false, false),
        (false, true, false, true),
        (true, true, false, false),
        (true, true, true, false),
    ];
    let keys = ["S1", "S2", "S3"];
    for n in 0..states.len().pow(3) {
        let each = [0, 1, 2].map(|i| states[n / states.len().pow(i) % states.len()]);
        for max_runs in [1, 10] {
            let (mut held, mut broken) = (vec![Place::Host], Vec::new());
            for (key, (on_component, on_item, component_broken, item_broken)) in
                keys.into_iter().zip(each)
            {
                held.extend(on_component.then(|| component(key)));
                held.extend(on_item.then(|| own(key)));
                broken.extend(component_broken.then(|| component(key)));
                broken.extend(item_broken.then(|| own(key)));
            }
            let items = keys.map(|key| queued(key, key)).to_vec();
            let mut world = World::new(items, &held, &broken);
            world.facts.max_runs = max_runs;
            world.passes(4);
            for (key, (_, _, component_broken, item_broken)) in keys.into_iter().zip(each) {
                let works = !component_broken && !item_broken;
                assert_eq!(world.started(key), works, "{key} of {each:?}");
            }
        }
    }
}

// The order of the items stays what it was for everything else.
#[test]
fn only_the_steps_that_share_a_due_hold_change_places() {
    let world = World::new(
        vec![queued("S1", "a"), queued("S2", "b"), queued("S3", "a")],
        &[own("S1"), component("a")],
        &[],
    );
    let got = decide(&world.facts);
    let keys: Vec<&str> = got
        .steps
        .iter()
        .filter_map(|s| match s {
            Step::StartRun { item, .. } => Some(item.key.as_str()),
            _ => None,
        })
        .collect();
    // S3 takes the turn of S1, and S2 keeps its own.
    assert_eq!(keys, ["S3", "S2"]);
}
