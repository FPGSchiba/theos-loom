//! At most one step per item and pass: the reconciler runs an item's steps one at a time (its
//! single flight), so a second step for the same item in one pass would be dropped, and a rule
//! that needs two steps must derive the second from what the first recorded.

use std::collections::HashSet;

use super::{With, backlog, epic, facts, failed, hold, repository, story};
use crate::decider::{IntakeVerdict, SlicingVerdict};
use crate::fault::Place;
use crate::kit::Role;
use crate::reconcile::holds::StepKind;
use crate::reconcile::{Facts, ItemFacts, NotCounted, PrState, RunOutcome, Step, next_steps};
use crate::state::{EpicStatus, EpicWork, ItemKind, StoryStatus, StoryWork};

fn item_of(step: &Step) -> (ItemKind, String) {
    let item = match step {
        Step::IntakeEpic { epic }
        | Step::ReviewSlicing { epic, .. }
        | Step::MergeSlicing { epic, .. } => epic,
        Step::IntakeStory { story } => story,
        Step::StartRun { item, .. }
        | Step::Settle { item, .. }
        | Step::Finish { item, .. }
        | Step::Retry { item, .. }
        | Step::Block { item, .. }
        | Step::PollPr { item, .. }
        | Step::Move { item, .. } => item,
    };
    (item.kind, item.key.clone())
}

fn outcomes() -> Vec<RunOutcome> {
    vec![
        RunOutcome::Running,
        RunOutcome::Unsettled,
        RunOutcome::Passed,
        RunOutcome::Escalated,
        failed("check failed"),
        RunOutcome::NotCounted {
            why: NotCounted::RateLimited { resets_at: None },
        },
        RunOutcome::NotCounted {
            why: NotCounted::AuthFailed,
        },
        RunOutcome::NotCounted {
            why: NotCounted::Interrupted,
        },
        RunOutcome::NotCounted {
            why: NotCounted::Fault { place: Place::Host },
        },
    ]
}

fn verdicts() -> Vec<Option<IntakeVerdict>> {
    vec![
        None,
        Some(IntakeVerdict::Accepted),
        Some(IntakeVerdict::Questions {
            questions: vec!["q".to_owned()],
        }),
        Some(IntakeVerdict::Escalated {
            reason: "r".to_owned(),
        }),
    ]
}

/// Every story in every state, with every outcome of its role's runs, once and twice failed.
fn stories() -> Vec<ItemFacts> {
    let mut all = Vec::new();
    for verdict in verdicts() {
        for changed in [false, true] {
            all.push(backlog("B").with(|i| {
                i.intake = verdict.clone();
                i.changed = changed;
            }));
        }
    }
    let states = [
        (StoryStatus::Queued, Role::Refiner),
        (StoryStatus::Refining, Role::Refiner),
        (StoryStatus::Refined, Role::Implementer),
        (StoryStatus::Implementing, Role::Implementer),
    ];
    for (status, role) in states {
        all.push(story("S", "E").story_at(status));
        for outcome in outcomes() {
            all.push(
                story("S", "E")
                    .story_at(status)
                    .run(1, role, 1, outcome.clone()),
            );
            all.push(
                story("S", "E")
                    .story_at(status)
                    .run(1, role, 1, failed("first"))
                    .run(2, role, 2, outcome),
            );
        }
    }
    for state in [
        PrState::Open,
        PrState::Closed,
        PrState::Merged { commit: None },
    ] {
        all.push(
            story("S", "E")
                .story_at(StoryStatus::InReview)
                .pr(7, 1, state, None),
        );
    }
    all.push(story("S", "E").story_at(StoryStatus::InReview));
    all.push(story("S", "E").story_at(StoryStatus::Blocked {
        from: StoryWork::Refining,
    }));
    all.push(story("S", "E").story_at(StoryStatus::Merged));
    all
}

/// Every epic in every state, with its intake verdicts, slicer runs and slicing PRs.
fn epics() -> Vec<ItemFacts> {
    let mut all = Vec::new();
    let statuses = [
        None,
        Some(EpicStatus::Intake),
        Some(EpicStatus::Slicing),
        Some(EpicStatus::Active),
        Some(EpicStatus::Done),
        Some(EpicStatus::Blocked {
            from: EpicWork::Intake,
        }),
        Some(EpicStatus::Blocked {
            from: EpicWork::Slicing,
        }),
        Some(EpicStatus::Blocked {
            from: EpicWork::Active,
        }),
    ];
    for status in statuses {
        for verdict in verdicts() {
            for changed in [false, true] {
                all.push(epic("E").with(|i| {
                    i.status = status.map(crate::state::ItemStatus::Epic);
                    i.intake = verdict.clone();
                    i.changed = changed;
                }));
            }
        }
    }
    for outcome in outcomes() {
        all.push(
            epic("E")
                .epic_at(EpicStatus::Slicing)
                .run(1, Role::Slicer, 1, outcome),
        );
    }
    let prs = [
        (PrState::Open, None),
        (PrState::Open, Some(SlicingVerdict::Approved)),
        (
            PrState::Open,
            Some(SlicingVerdict::Returned {
                reasons: vec!["r".to_owned()],
            }),
        ),
        (
            PrState::Open,
            Some(SlicingVerdict::Escalated {
                reason: "r".to_owned(),
            }),
        ),
        (PrState::Closed, None),
        (PrState::Merged { commit: None }, None),
    ];
    for (state, verdict) in prs {
        all.push(
            epic("E")
                .epic_at(EpicStatus::Slicing)
                .run(1, Role::Slicer, 1, RunOutcome::Passed)
                .pr(3, 1, state, verdict),
        );
    }
    all
}

fn assert_single(facts: &Facts) {
    let got = next_steps(facts);
    let mut seen = HashSet::new();
    for step in &got {
        assert!(
            seen.insert(item_of(step)),
            "two steps for one item in a pass: {got:?}\nfrom {facts:?}"
        );
    }
}

#[test]
fn no_pass_gives_an_item_two_steps() {
    // The epic's own stories, in every state, sit beside it; slots never run out.
    let stories = stories();
    for e in epics() {
        for s in &stories {
            let mut f = facts(vec![e.clone(), s.clone()]);
            f.max_runs = 10;
            assert_single(&f);
            for place in [Place::Claude, Place::Decider, repository("o/planning")] {
                f.holds = vec![hold(place, StepKind::Start, None)];
                assert_single(&f);
            }
        }
    }
    // An epic with several stories without a state queues each of them, one step each.
    let mut f = facts(vec![
        epic("E")
            .epic_at(EpicStatus::Intake)
            .with(|i| i.intake = Some(IntakeVerdict::Accepted)),
        story("S1", "E"),
        story("S2", "E"),
    ]);
    f.max_runs = 10;
    assert_single(&f);
}

// A step that ends while the pass gathers must not be decided again from what was read before.
#[test]
fn an_item_in_flight_gets_no_step_and_takes_no_place() {
    let busy = story("S1", "E")
        .story_at(StoryStatus::Queued)
        .with(|i| i.in_flight = true);
    let free = story("S2", "E").story_at(StoryStatus::Queued);
    assert_eq!(
        next_steps(&facts(vec![busy, free.clone()])),
        vec![Step::StartRun {
            item: free.item,
            role: Role::Refiner,
            attempt: 1
        }]
    );
    // Nor does an epic queue a story whose own step is in progress.
    let e = epic("E").epic_at(EpicStatus::Active);
    let new = story("S3", "E").with(|i| i.in_flight = true);
    assert_eq!(next_steps(&facts(vec![e, new])), vec![]);
}
