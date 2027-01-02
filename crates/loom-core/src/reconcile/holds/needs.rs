//! Which places a step needs (spec P05 §11.2): one table, so that a new step is one line.

use crate::fault::Place;
use crate::reconcile::facts::ItemFacts;
use crate::reconcile::step::Step;
use crate::state::ItemKind;

/// The repositories that are the same for every item of the project, as `owner/name`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    /// The planning repository.
    pub planning_repo: String,
    /// The workflow kit's; `None` when its URL names none, so that no fault is placed there.
    pub kit_repo: Option<String>,
}

/// What a step uses; which place that is depends on its item.
#[derive(Debug, Clone, Copy)]
enum Use {
    Host,
    Claude,
    /// The repository the item's work and its pull request are in: the planning repository for an
    /// epic, the component's for a story.
    Repository,
    Kit,
    Component,
    Decider,
}

/// Everything a step may use.
const ALL: &[Use] = &[
    Use::Host,
    Use::Claude,
    Use::Repository,
    Use::Kit,
    Use::Component,
    Use::Decider,
];

/// The table: what each step uses besides its own item. `None` for a step that needs only the
/// database.
fn uses(step: &Step) -> Option<&'static [Use]> {
    match step {
        Step::IntakeEpic { .. } | Step::IntakeStory { .. } => Some(&[Use::Decider]),
        Step::StartRun { .. } | Step::Retry { .. } => Some(ALL),
        Step::Settle { .. } => Some(&[Use::Host, Use::Repository]),
        Step::Finish { .. } | Step::MergeSlicing { .. } | Step::PollPr { .. } => {
            Some(&[Use::Repository])
        }
        Step::ReviewSlicing { .. } => Some(&[Use::Repository, Use::Decider]),
        Step::Block { .. } | Step::Move { .. } => None,
    }
}

/// The places that `step` of `item` needs, each once. A step that needs only the database needs
/// none.
#[must_use]
pub fn needs(step: &Step, item: &ItemFacts, places: &Places) -> Vec<Place> {
    uses(step).map_or_else(Vec::new, |uses| places_of(uses, item, places))
}

/// Every place that some step of `item` may need.
pub(in crate::reconcile) fn may_need(item: &ItemFacts, places: &Places) -> Vec<Place> {
    places_of(ALL, item, places)
}

/// The places behind `uses` for `item`, and the item itself.
fn places_of(uses: &[Use], item: &ItemFacts, places: &Places) -> Vec<Place> {
    let mut needed: Vec<Place> = Vec::with_capacity(uses.len() + 1);
    let behind = uses.iter().filter_map(|u| place_of(*u, item, places));
    for place in behind.chain([item_place(item)]) {
        if !needed.contains(&place) {
            needed.push(place);
        }
    }
    needed
}

fn place_of(used: Use, item: &ItemFacts, places: &Places) -> Option<Place> {
    let repository = |repo: &String| Place::Repository { repo: repo.clone() };
    let component = || Place::Component {
        component: item.item.component.clone(),
    };
    match used {
        Use::Host => Some(Place::Host),
        Use::Claude => Some(Place::Claude),
        Use::Repository => Some(match (item.item.kind, &item.repository) {
            (ItemKind::Epic, _) => repository(&places.planning_repo),
            (ItemKind::Story, Ok(repo)) => repository(repo),
            // Its `component.toml` names none: that is what is broken.
            (ItemKind::Story, Err(_)) => component(),
        }),
        Use::Kit => places.kit_repo.as_ref().map(repository),
        Use::Component => Some(component()),
        Use::Decider => Some(Place::Decider),
    }
}

/// The place that is the item itself.
pub(in crate::reconcile) fn item_place(item: &ItemFacts) -> Place {
    Place::Item {
        kind: item.item.kind,
        key: item.item.key.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::Role;
    use crate::reconcile::holds::StepKind;
    use crate::reconcile::tests::{With, backlog, epic, places, repository, rid, story};
    use crate::state::{Cause, StoryState, Target};

    fn component() -> Place {
        Place::Component {
            component: "c".to_owned(),
        }
    }

    fn start(item: &ItemFacts, role: Role) -> Step {
        Step::StartRun {
            item: item.item.clone(),
            role,
            attempt: 1,
        }
    }

    // AC: TU-05.4
    #[test]
    fn the_start_of_a_story_s_run_needs_all_that_a_run_uses() {
        let s = story("S1", "E");
        let retry = Step::Retry {
            item: s.item.clone(),
            role: Role::Implementer,
            failed: rid(1),
        };
        for step in [start(&s, Role::Refiner), retry] {
            assert_eq!(
                needs(&step, &s, &places()),
                [
                    Place::Host,
                    Place::Claude,
                    repository("o/c"),
                    repository("o/kit"),
                    component(),
                    Place::Decider,
                    item_place(&s),
                ],
                "{step:?}"
            );
        }
    }

    // AC: TU-05.4
    #[test]
    fn the_start_of_a_slicer_needs_the_planning_repo_in_place_of_the_component_s() {
        let e = epic("E");
        assert_eq!(
            needs(&start(&e, Role::Slicer), &e, &places()),
            [
                Place::Host,
                Place::Claude,
                repository("o/planning"),
                repository("o/kit"),
                component(),
                Place::Decider,
                item_place(&e),
            ]
        );
    }

    // AC: TU-05.4
    #[test]
    fn an_intake_needs_the_decider() {
        let (e, b) = (epic("E"), backlog("B"));
        let of_epic = Step::IntakeEpic {
            epic: e.item.clone(),
        };
        let of_story = Step::IntakeStory {
            story: b.item.clone(),
        };
        for (step, item) in [(of_epic, e), (of_story, b)] {
            assert_eq!(
                needs(&step, &item, &places()),
                [Place::Decider, item_place(&item)]
            );
        }
    }

    // It captures in a container, and its verdict asks GitHub; it uses neither the account nor the
    // decider, so a long rate limit does not hold finished work back.
    // AC: TU-05.4
    #[test]
    fn a_settle_needs_the_host_and_its_repository() {
        for (item, repo) in [(story("S1", "E"), "o/c"), (epic("E"), "o/planning")] {
            let settle = Step::Settle {
                item: item.item.clone(),
                run: rid(1),
            };
            assert_eq!(settle.kind(), Some(StepKind::Settle));
            assert_eq!(
                needs(&settle, &item, &places()),
                [Place::Host, repository(repo), item_place(&item)]
            );
        }
    }

    // AC: TU-05.4
    #[test]
    fn a_finish_and_the_state_of_a_pr_need_the_pr_s_repository() {
        for (item, repo) in [(story("S1", "E"), "o/c"), (epic("E"), "o/planning")] {
            let finish = Step::Finish {
                item: item.item.clone(),
                run: rid(1),
            };
            let poll = Step::PollPr {
                item: item.item.clone(),
                pr: 1,
            };
            for step in [finish, poll] {
                assert_eq!(
                    needs(&step, &item, &places()),
                    [repository(repo), item_place(&item)],
                    "{step:?}"
                );
            }
        }
    }

    // AC: TU-05.4
    #[test]
    fn a_slicing_pr_needs_the_planning_repo_and_its_review_the_decider_too() {
        let e = epic("E");
        let review = Step::ReviewSlicing {
            epic: e.item.clone(),
            pr: 1,
        };
        let merge = Step::MergeSlicing {
            epic: e.item.clone(),
            pr: 1,
        };
        let planning = || repository("o/planning");
        assert_eq!(
            needs(&review, &e, &places()),
            [planning(), Place::Decider, item_place(&e)]
        );
        assert_eq!(needs(&merge, &e, &places()), [planning(), item_place(&e)]);
    }

    #[test]
    fn a_step_that_needs_only_the_database_needs_no_place() {
        let s = story("S1", "E");
        let block = Step::Block {
            item: s.item.clone(),
            runs: Vec::new(),
            note: "n".to_owned(),
        };
        let queue = Step::Move {
            item: s.item.clone(),
            to: Target::Story(StoryState::Queued),
            cause: Cause::IntakeAccepted,
        };
        for step in [block, queue] {
            assert_eq!(step.kind(), None);
            assert_eq!(needs(&step, &s, &places()), []);
        }
    }

    // Its `component.toml` is what is broken, so that is the place.
    // AC: TU-05.4
    #[test]
    fn a_story_whose_component_names_no_repository_needs_the_component() {
        let s = story("S1", "E").with(|i| i.repository = Err("bad URL".to_owned()));
        let finish = Step::Finish {
            item: s.item.clone(),
            run: rid(1),
        };
        assert_eq!(needs(&finish, &s, &places()), [component(), item_place(&s)]);
        let got = needs(&start(&s, Role::Refiner), &s, &places());
        assert_eq!(got.iter().filter(|p| **p == component()).count(), 1);
    }

    #[test]
    fn without_a_known_kit_repository_none_is_needed() {
        let s = story("S1", "E");
        let unknown = Places {
            kit_repo: None,
            ..places()
        };
        let got = needs(&start(&s, Role::Refiner), &s, &unknown);
        let repositories = got
            .iter()
            .filter(|p| matches!(p, Place::Repository { .. }))
            .count();
        assert_eq!(repositories, 1, "{got:?}");
    }

    #[test]
    fn what_an_item_may_need_covers_every_step_of_it() {
        let (s, e) = (story("S1", "E"), epic("E"));
        let review = Step::ReviewSlicing {
            epic: e.item.clone(),
            pr: 1,
        };
        let intake = Step::IntakeEpic {
            epic: e.item.clone(),
        };
        let steps = [
            (start(&s, Role::Refiner), &s),
            (start(&e, Role::Slicer), &e),
            (review, &e),
            (intake, &e),
        ];
        for (step, item) in steps {
            let (may, needed) = (may_need(item, &places()), needs(&step, item, &places()));
            assert!(!needed.is_empty(), "{step:?}");
            assert!(needed.iter().all(|p| may.contains(p)), "{step:?}: {may:?}");
        }
    }
}
