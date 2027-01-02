//! What a hold stops, who tries it again, and when it is over (spec P05 §11.3).

use super::{With, epic, facts, hold, places, repository, story};
use crate::component::{ComponentStatus, PauseCause};
use crate::decider::{IntakeVerdict, SlicingVerdict};
use crate::fault::Place;
use crate::kit::Role;
use crate::reconcile::holds::{Hold, Places, StepKind};
use crate::reconcile::{Decision, Facts, ItemFacts, NotCounted, PrState, RunOutcome, Step, decide};
use crate::state::{EpicStatus, StoryStatus};

/// The pass over `items` at 1000 with `holds`, and places for ten runs.
fn wide(items: Vec<ItemFacts>, holds: Vec<Hold>) -> Facts {
    Facts {
        max_runs: 10,
        holds,
        ..facts(items)
    }
}

fn queued(key: &str) -> ItemFacts {
    story(key, "E").story_at(StoryStatus::Queued)
}

/// A story whose refiner passed: its finish is due.
fn passed(key: &str) -> ItemFacts {
    story(key, "E")
        .story_at(StoryStatus::Refining)
        .run(1, Role::Refiner, 1, RunOutcome::Passed)
}

/// A story whose refiner ended and was not judged yet: its settling is due.
fn unsettled(key: &str) -> ItemFacts {
    story(key, "E")
        .story_at(StoryStatus::Refining)
        .run(1, Role::Refiner, 1, RunOutcome::Unsettled)
}

/// A story whose pull request is open: reading its state is due.
fn in_review(key: &str) -> ItemFacts {
    story(key, "E")
        .story_at(StoryStatus::InReview)
        .pr(7, 2, PrState::Open, None)
}

/// An epic whose slicer is due.
fn slicing(key: &str) -> ItemFacts {
    epic(key).epic_at(EpicStatus::Slicing)
}

/// An epic whose slicing pull request `verdict` was given on.
fn sliced(key: &str, verdict: Option<SlicingVerdict>) -> ItemFacts {
    slicing(key)
        .run(1, Role::Slicer, 1, RunOutcome::Passed)
        .pr(5, 1, PrState::Open, verdict)
}

/// The same item in another component, whose repository is `repo`.
fn in_component(item: ItemFacts, component: &str, repo: &str) -> ItemFacts {
    item.with(|i| {
        i.item.component = component.to_owned();
        i.repository = Ok(repo.to_owned());
    })
}

fn own(item: &ItemFacts) -> Place {
    Place::Item {
        kind: item.item.kind,
        key: item.item.key.clone(),
    }
}

fn component(id: &str) -> Place {
    Place::Component {
        component: id.to_owned(),
    }
}

/// The items that got a step, with its kind.
fn went(decision: &Decision) -> Vec<(&str, StepKind)> {
    decision
        .steps
        .iter()
        .filter_map(|step| {
            let item = match step {
                Step::IntakeEpic { epic: item }
                | Step::ReviewSlicing { epic: item, .. }
                | Step::MergeSlicing { epic: item, .. }
                | Step::IntakeStory { story: item }
                | Step::StartRun { item, .. }
                | Step::Settle { item, .. }
                | Step::Finish { item, .. }
                | Step::Retry { item, .. }
                | Step::Block { item, .. }
                | Step::PollPr { item, .. }
                | Step::Move { item, .. } => item,
            };
            Some((item.key.as_str(), step.kind()?))
        })
        .collect()
}

// AC: TU-05.4
#[test]
fn a_held_place_stops_every_kind_of_step_until_one_of_the_hold_s_own_kind_is_due() {
    let items = vec![queued("S1"), passed("S2"), passed("S3"), in_review("S4")];
    let held_by = |next_try| vec![hold(repository("o/c"), StepKind::Finish, next_try)];

    let before = decide(&wide(items.clone(), held_by(Some(1001))));
    assert_eq!(before.steps, []);
    assert_eq!(before.tried, []);
    let back: Vec<&str> = before.held.iter().map(|(_, _, key)| key.as_str()).collect();
    assert_eq!(back, ["S1", "S2", "S3", "S4"]);
    assert_eq!(before.over, []);

    let due = decide(&wide(items, held_by(Some(1000))));
    assert_eq!(went(&due), [("S2", StepKind::Finish)]);
    assert_eq!(due.tried, [(repository("o/c"), StepKind::Finish)]);
    let back: Vec<&str> = due.held.iter().map(|(_, _, key)| key.as_str()).collect();
    assert_eq!(back, ["S1", "S3", "S4"]);
}

// AC: TU-05.1
#[test]
fn a_story_whose_component_is_held_leaves_the_only_slot_to_the_next_component() {
    let first = queued("S1");
    let second = in_component(queued("S2"), "d", "o/d");
    let f = Facts {
        max_runs: 1,
        ..wide(
            vec![first, second],
            vec![hold(component("c"), StepKind::Start, Some(1001))],
        )
    };
    let got = decide(&f);
    assert_eq!(went(&got), [("S2", StepKind::Start)]);
    assert_eq!(
        got.held,
        [(component("c"), StepKind::Start, "S1".to_owned())]
    );
}

// AC: TU-05.4
#[test]
fn of_three_stories_one_start_tries_a_due_host_hold() {
    let got = decide(&wide(
        vec![queued("S1"), queued("S2"), queued("S3")],
        vec![hold(Place::Host, StepKind::Start, Some(1000))],
    ));
    assert_eq!(went(&got), [("S1", StepKind::Start)]);
    assert_eq!(got.tried, [(Place::Host, StepKind::Start)]);
}

// Each needs the place of the other's hold.
// AC: TU-05.4
#[test]
fn due_holds_of_two_kinds_are_both_tried_in_one_pass() {
    for (start, finish) in [("S1", "S2"), ("S2", "S1")] {
        let got = decide(&wide(
            vec![queued(start), passed(finish)],
            vec![
                hold(repository("o/c"), StepKind::Start, Some(1000)),
                hold(repository("o/c"), StepKind::Finish, Some(1000)),
            ],
        ));
        let mut kinds: Vec<StepKind> = went(&got).into_iter().map(|(_, kind)| kind).collect();
        kinds.sort_by_key(|kind| kind.as_str());
        assert_eq!(kinds, [StepKind::Finish, StepKind::Start], "{start}");
        assert_eq!(got.tried.len(), 2);
        assert_eq!(got.held, []);
    }
}

// AC: TU-05.4
#[test]
fn a_start_tries_all_its_due_holds_at_once_and_none_while_another_is_not_due() {
    let holds = |claude| {
        vec![
            hold(Place::Host, StepKind::Start, Some(1000)),
            hold(Place::Claude, StepKind::Start, claude),
        ]
    };
    let both = decide(&wide(vec![queued("S1")], holds(Some(999))));
    assert_eq!(went(&both), [("S1", StepKind::Start)]);
    assert_eq!(both.tried.len(), 2);
    for not_due in [Some(1001), None] {
        let got = decide(&wide(vec![queued("S1")], holds(not_due)));
        assert_eq!(got.steps, [], "{not_due:?}");
        assert_eq!(got.tried, []);
        assert_eq!(got.over, []);
    }
}

// AC: TU-05.4
#[test]
fn a_hold_whose_step_is_gone_is_over() {
    let merged = story("S1", "E").story_at(StoryStatus::Merged);
    let held = [
        hold(own(&merged), StepKind::Finish, Some(1001)),
        hold(Place::Host, StepKind::Start, None),
        // The poll is no item's step: nobody here knows whether it is due.
        hold(repository("o/planning"), StepKind::Poll, Some(1001)),
    ];
    let got = decide(&wide(vec![merged.clone()], held.to_vec()));
    assert_eq!(
        got.over,
        [
            (own(&merged), StepKind::Finish),
            (Place::Host, StepKind::Start)
        ]
    );
    // A step of another kind that needs the place does not keep it.
    let got = decide(&wide(
        vec![passed("S1")],
        vec![hold(repository("o/c"), StepKind::Start, Some(1001))],
    ));
    assert_eq!(got.steps, []);
    assert_eq!(got.over, [(repository("o/c"), StepKind::Start)]);
    // Nor does a story whose component may start nothing.
    let paused = queued("S1").with(|i| {
        i.component = ComponentStatus::Active.with(PauseCause::Jann);
    });
    let got = decide(&wide(
        vec![paused],
        vec![hold(Place::Host, StepKind::Start, Some(1001))],
    ));
    assert_eq!(got.over, [(Place::Host, StepKind::Start)]);
    assert_eq!(got.held, []);
}

// AC: TU-05.4
#[test]
fn a_poll_hold_stops_only_what_uses_the_planning_repo() {
    let got = decide(&wide(
        vec![slicing("E1"), queued("S1")],
        vec![hold(repository("o/planning"), StepKind::Poll, Some(1000))],
    ));
    assert_eq!(went(&got), [("S1", StepKind::Start)]);
    assert_eq!(got.tried, []);
}

// AC: TU-05.4
#[test]
fn a_due_start_without_a_free_slot_neither_tries_its_hold_nor_ends_it() {
    let f = Facts {
        running: 1,
        max_runs: 1,
        ..wide(
            vec![queued("S1")],
            vec![hold(Place::Host, StepKind::Start, Some(1000))],
        )
    };
    let got = decide(&f);
    assert_eq!(got.steps, []);
    assert_eq!(got.tried, []);
    assert_eq!(got.over, []);
    assert_eq!(got.held, [], "it waits for the slot");
}

/// Holds of two kinds on places that a story of component `c` may need, and one on another's.
fn start_and_finish_holds() -> Vec<Hold> {
    vec![
        hold(Place::Host, StepKind::Start, Some(1001)),
        hold(repository("o/c"), StepKind::Finish, Some(1001)),
        hold(repository("o/d"), StepKind::Finish, Some(1001)),
    ]
}

// Nobody here knows what the step in progress is. It may be the try of any of them, and ending its
// hold would start the gaps again.
// AC: TU-05.4
#[test]
fn an_item_in_flight_keeps_every_hold_it_may_be_trying() {
    let in_flight = queued("S1").with(|i| i.in_flight = true);
    let got = decide(&wide(vec![in_flight], start_and_finish_holds()));
    assert_eq!(got.steps, []);
    assert_eq!(got.over, [(repository("o/d"), StepKind::Finish)]);
}

// Its step is known: it is the start of that run.
// AC: TU-05.4
#[test]
fn an_item_whose_run_is_running_keeps_only_the_holds_of_a_start() {
    let running = story("S1", "E").story_at(StoryStatus::Refining).run(
        1,
        Role::Refiner,
        1,
        RunOutcome::Running,
    );
    // The reconciler's step goes on as long as the run does.
    let in_flight = running.clone().with(|i| i.in_flight = true);
    for busy in [running, in_flight] {
        let got = decide(&wide(vec![busy], start_and_finish_holds()));
        assert_eq!(got.steps, []);
        assert_eq!(
            got.over,
            [
                (repository("o/c"), StepKind::Finish),
                (repository("o/d"), StepKind::Finish)
            ]
        );
    }
}

// AC: TU-05.4, TU-05.6
#[test]
fn a_review_s_hold_on_the_decider_is_over_while_another_story_is_implemented() {
    let implementing = story("S1", "E")
        .story_at(StoryStatus::Implementing)
        .run(1, Role::Implementer, 1, RunOutcome::Running)
        .with(|i| i.in_flight = true);
    let got = decide(&wide(
        vec![implementing],
        vec![hold(Place::Decider, StepKind::SlicingPr, Some(1001))],
    ));
    assert_eq!(got.over, [(Place::Decider, StepKind::SlicingPr)]);
}

// AC: TU-05.6
#[test]
fn a_held_slicer_does_not_keep_the_next_epic_from_being_sliced() {
    let got = decide(&wide(
        vec![slicing("E1"), slicing("E2")],
        vec![hold(own(&slicing("E1")), StepKind::Start, Some(1001))],
    ));
    assert_eq!(went(&got), [("E2", StepKind::Start)]);
    assert_eq!(got.waiting, []);
}

// The waiting slicer's start can't come before the other slicing ends, and that needs the held
// place: they would wait for each other for ever.
// AC: TU-05.6
#[test]
fn a_slicer_that_waits_for_another_slicing_does_not_keep_a_hold() {
    let to_merge = sliced("E1", Some(SlicingVerdict::Approved));
    let got = decide(&wide(
        vec![to_merge, slicing("E2")],
        vec![hold(repository("o/planning"), StepKind::Start, Some(1001))],
    ));
    assert_eq!(got.steps, []);
    assert_eq!(got.waiting.len(), 1);
    assert_eq!(got.over, [(repository("o/planning"), StepKind::Start)]);
}

// Jann may merge or close it while the decider is away.
// AC: TU-05.6
#[test]
fn a_slicing_pr_whose_review_is_held_is_still_polled() {
    let got = decide(&wide(
        vec![sliced("E1", None)],
        vec![hold(Place::Decider, StepKind::SlicingPr, Some(1001))],
    ));
    assert_eq!(went(&got), [("E1", StepKind::PrState)]);
    assert_eq!(got.over, []);
}

// AC: TU-05.4
#[test]
fn an_item_s_own_hold_stops_no_step_that_needs_only_the_database() {
    let asked = epic("E1").epic_at(EpicStatus::Intake).with(|i| {
        i.intake = Some(IntakeVerdict::Questions {
            questions: vec!["which?".to_owned()],
        });
    });
    let got = decide(&wide(
        vec![asked.clone()],
        vec![hold(own(&asked), StepKind::Intake, Some(1001))],
    ));
    assert!(matches!(got.steps.as_slice(), [Step::Block { .. }]));
    assert_eq!(got.over, [(own(&asked), StepKind::Intake)]);
}

// The story waits for the reset, and so does the account's hold: another story must not find it
// gone.
// AC: TU-05.4
#[test]
fn a_story_that_waits_for_the_rate_limit_keeps_the_account_s_hold() {
    let limited = story("S1", "E").story_at(StoryStatus::Refining).run(
        1,
        Role::Refiner,
        1,
        RunOutcome::NotCounted {
            why: NotCounted::RateLimited {
                resets_at: Some(2000),
            },
        },
    );
    let got = decide(&wide(
        vec![limited],
        vec![
            hold(Place::Claude, StepKind::Start, Some(2000)),
            hold(Place::Host, StepKind::Start, Some(1001)),
        ],
    ));
    assert_eq!(got.steps, []);
    assert_eq!(got.over, [(Place::Host, StepKind::Start)]);
    assert_eq!(
        got.held,
        [(Place::Claude, StepKind::Start, "S1".to_owned())]
    );
}

#[test]
fn nothing_held_says_nothing_of_holds() {
    let got = decide(&wide(vec![queued("S1"), passed("S2")], Vec::new()));
    assert_eq!(went(&got).len(), 2);
    assert_eq!((got.tried, got.held, got.over), (vec![], vec![], vec![]));
    assert_eq!(got.later, vec![]);
}

// A repository used for two things is one place: the kit's here is the component's.
#[test]
fn an_item_is_held_back_once_by_a_hold() {
    let f = Facts {
        places: Places {
            kit_repo: Some("o/c".to_owned()),
            ..places()
        },
        ..wide(
            vec![queued("S1")],
            vec![hold(repository("o/c"), StepKind::Start, Some(1001))],
        )
    };
    assert_eq!(decide(&f).held.len(), 1);
    // An epic's held merge falls back to the poll, which the same hold stops too.
    let e = sliced("E1", Some(SlicingVerdict::Approved));
    let got = decide(&wide(
        vec![e],
        vec![hold(
            repository("o/planning"),
            StepKind::SlicingPr,
            Some(1001),
        )],
    ));
    assert_eq!(got.held.len(), 1);
}

// A host that cannot capture takes no new paid work, whoever would try another hold with it.
// AC: TU-05.4
#[test]
fn while_captures_fail_on_the_host_no_run_starts() {
    let items = vec![unsettled("S1"), queued("S2"), queued("S3")];
    let holds = vec![
        hold(Place::Host, StepKind::Settle, Some(1001)),
        hold(repository("o/c"), StepKind::Start, Some(1000)),
    ];
    let waits = decide(&wide(items.clone(), holds));
    assert_eq!(waits.steps, []);
    assert_eq!(waits.tried, []);
    let host: Vec<&str> = waits
        .held
        .iter()
        .filter(|(place, _, _)| *place == Place::Host)
        .map(|(_, _, key)| key.as_str())
        .collect();
    assert_eq!(host, ["S1", "S2", "S3"]);
    assert_eq!(waits.over, []);

    // Its own try is due: the one that settles goes, and only that.
    let due = vec![hold(Place::Host, StepKind::Settle, Some(1000))];
    let tried = decide(&wide(items, due));
    assert_eq!(went(&tried), [("S1", StepKind::Settle)]);
    assert_eq!(tried.tried, [(Place::Host, StepKind::Settle)]);
}

// Each needs the place the other is held at; were either to wait for the other, both would for ever.
// AC: TU-05.4
#[test]
fn a_start_and_a_settle_that_hold_each_other_s_places_both_try_in_one_pass() {
    let holds = vec![
        hold(Place::Host, StepKind::Start, Some(1000)),
        hold(repository("o/c"), StepKind::Settle, Some(1000)),
    ];
    for (first, second) in [
        (unsettled("S1"), queued("S2")),
        (queued("S1"), unsettled("S2")),
    ] {
        let got = decide(&wide(vec![first, second], holds.clone()));
        assert_eq!(got.steps.len(), 2, "{:?}", got.steps);
        assert_eq!(
            got.tried,
            [
                (Place::Host, StepKind::Start),
                (repository("o/c"), StepKind::Settle)
            ]
        );
        assert_eq!(got.over, []);
    }
}

// The disk refused the finish: it waits like any other, and whoever does not need the host for it goes on.
// AC: TU-05.4
#[test]
fn a_finish_waits_for_its_own_hold_on_the_host_and_not_for_a_start_s() {
    let items = vec![passed("S1")];
    let held_by = |kind, next_try| vec![hold(Place::Host, kind, Some(next_try))];

    let waits = decide(&wide(items.clone(), held_by(StepKind::Finish, 1001)));
    assert_eq!(waits.steps, []);
    assert_eq!(waits.over, [], "its try is still to come");
    assert_eq!(
        waits.held,
        [(Place::Host, StepKind::Finish, "S1".to_owned())]
    );

    let due = decide(&wide(items.clone(), held_by(StepKind::Finish, 1000)));
    assert_eq!(went(&due), [("S1", StepKind::Finish)]);
    assert_eq!(due.tried, [(Place::Host, StepKind::Finish)]);

    let other = decide(&wide(items, held_by(StepKind::Start, 1001)));
    assert_eq!(went(&other), [("S1", StepKind::Finish)]);
}

// An intake polls for itself; while it does, what it may be trying is not over.
// AC: TU-05.4
#[test]
fn an_intake_s_hold_on_the_planning_repo_stays_while_the_intake_is_in_progress() {
    let planning = hold(repository("o/planning"), StepKind::Intake, Some(1060));
    let busy = story("S1", "E").with(|i| {
        i.item.epic = None;
        i.in_flight = true;
    });
    let got = decide(&wide(vec![busy.clone()], vec![planning.clone()]));
    assert_eq!(got.over, []);

    let waits = decide(&wide(
        vec![busy.with(|i| i.in_flight = false)],
        vec![planning],
    ));
    assert_eq!((waits.steps, waits.over), (vec![], vec![]));
}
