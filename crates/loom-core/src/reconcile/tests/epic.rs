//! Rows of §5.3 for epics: intake, slicing (R-o), the changes of R-q, and `done`.

use super::{With, epic, failed, rid, steps, story};
use crate::component::{ComponentStatus, PauseCause};
use crate::decider::{IntakeVerdict, SlicingVerdict};
use crate::kit::Role;
use crate::reconcile::{Mark, PrState, RunOutcome, SlicingMode, Step};
use crate::state::{
    Cause, EpicState, EpicStatus, EpicWork, ItemRef, StoryState, StoryStatus, Target,
};

fn intake(key: &str) -> Step {
    Step::IntakeEpic {
        epic: epic(key).item,
    }
}

fn mv(item: &ItemRef, to: Target, cause: Cause) -> Step {
    Step::Move {
        item: item.clone(),
        to,
        cause,
    }
}

fn queue(item: &ItemRef, cause: Cause) -> Step {
    mv(item, Target::Story(StoryState::Queued), cause)
}

/// An epic in `slicing` whose slicer run 1 passed.
fn sliced() -> crate::reconcile::ItemFacts {
    epic("E")
        .epic_at(EpicStatus::Slicing)
        .run(1, Role::Slicer, 1, RunOutcome::Passed)
}

#[test]
fn a_new_ready_epic_is_taken_in() {
    assert_eq!(steps(vec![epic("E")]), vec![intake("E")]);
    for mark in [Mark::Paused, Mark::Dropped] {
        assert_eq!(steps(vec![epic("E").with(|i| i.mark = mark)]), vec![]);
    }
}

#[test]
fn an_epic_in_intake_without_a_verdict_is_asked_again() {
    let e = epic("E").epic_at(EpicStatus::Intake);
    assert_eq!(steps(vec![e]), vec![intake("E")]);
}

// AC: TU-05.6
#[test]
fn an_accepted_epic_without_stories_goes_to_slicing() {
    let e = epic("E")
        .epic_at(EpicStatus::Intake)
        .with(|i| i.intake = Some(IntakeVerdict::Accepted));
    assert_eq!(
        steps(vec![e.clone()]),
        vec![mv(
            &e.item,
            Target::Epic(EpicState::Slicing),
            Cause::IntakeAccepted
        )]
    );
}

#[test]
fn an_accepted_epic_with_stories_goes_active_and_queues_them() {
    let e = epic("E").epic_at(EpicStatus::Intake).with(|i| {
        i.intake = Some(IntakeVerdict::AcceptedWithNotes {
            notes: "n".to_owned(),
        });
    });
    let s1 = story("S1", "E");
    let s2 = story("S2", "E");
    let dropped = story("S3", "E").with(|i| i.mark = Mark::Dropped);
    let other = story("X1", "F");
    assert_eq!(
        steps(vec![s2.clone(), dropped, other, e.clone(), s1.clone()]),
        vec![
            mv(
                &e.item,
                Target::Epic(EpicState::Active),
                Cause::IntakeAccepted
            ),
            queue(&s1.item, Cause::IntakeAccepted),
            queue(&s2.item, Cause::IntakeAccepted),
        ]
    );
}

#[test]
fn an_accepted_re_intake_queues_only_stories_without_a_state() {
    let e = epic("E")
        .epic_at(EpicStatus::Intake)
        .with(|i| i.intake = Some(IntakeVerdict::Accepted));
    let running = story("S1", "E").story_at(StoryStatus::Implementing);
    let merged = story("S2", "E").story_at(StoryStatus::Merged);
    let new = story("S3", "E");
    let got = steps(vec![e.clone(), running, merged, new.clone()]);
    assert_eq!(
        got[0],
        mv(
            &e.item,
            Target::Epic(EpicState::Active),
            Cause::IntakeAccepted
        )
    );
    assert!(
        got.contains(&queue(&new.item, Cause::IntakeAccepted)),
        "{got:?}"
    );
    let queued: Vec<_> = got
        .iter()
        .filter(|s| {
            matches!(
                s,
                Step::Move {
                    to: Target::Story(_),
                    ..
                }
            )
        })
        .collect();
    assert_eq!(queued.len(), 1, "{got:?}");
}

#[test]
fn an_epic_intake_with_questions_or_an_escalation_blocks() {
    for (verdict, says) in [
        (
            IntakeVerdict::Questions {
                questions: vec!["scope?".to_owned()],
            },
            "scope?",
        ),
        (
            IntakeVerdict::Escalated {
                reason: "unclear".to_owned(),
            },
            "unclear",
        ),
    ] {
        let e = epic("E")
            .epic_at(EpicStatus::Intake)
            .with(|i| i.intake = Some(verdict));
        let got = steps(vec![e.clone()]);
        assert!(
            matches!(got.as_slice(), [Step::Block { item, runs, note }]
                if *item == e.item && runs.is_empty() && note.contains(says)),
            "{got:?}"
        );
    }
}

// AC: TU-05.6
#[test]
fn an_epic_in_slicing_without_a_slicer_run_starts_one() {
    let e = epic("E").epic_at(EpicStatus::Slicing);
    assert_eq!(
        steps(vec![e.clone()]),
        vec![Step::StartRun {
            item: e.item.clone(),
            role: Role::Slicer,
            attempt: 1
        }]
    );
    // A slicer is never compliance work: a drift pause holds it.
    let drifted = e.with(|i| {
        i.component = ComponentStatus::Active.with(PauseCause::Drift {
            rules: ["R3".to_owned()].into(),
        });
    });
    assert_eq!(steps(vec![drifted]), vec![]);
}

// A slicing belongs to its intake: the PR of an earlier one, merged or open, says nothing about
// the slicing that begins now.
// AC: TU-05.6
#[test]
fn a_pr_of_an_earlier_slicing_does_not_count_for_a_new_one() {
    let start = |e: &crate::reconcile::ItemFacts| Step::StartRun {
        item: e.item.clone(),
        role: Role::Slicer,
        attempt: 1,
    };
    let states = [
        PrState::Merged { commit: None },
        PrState::Open,
        PrState::Closed,
    ];
    for state in states {
        let e = epic("E").epic_at(EpicStatus::Slicing).pr(
            5,
            99,
            state.clone(),
            Some(SlicingVerdict::Approved),
        );
        assert_eq!(steps(vec![e.clone()]), vec![start(&e)], "{state:?}");
        // The new slicer passed: its own pull request is what comes next.
        let passed = e.run(1, Role::Slicer, 1, RunOutcome::Passed);
        assert_eq!(
            steps(vec![passed.clone()]),
            vec![Step::Finish {
                item: passed.item,
                run: rid(1)
            }],
            "{state:?}"
        );
    }
}

// AC: TU-05.6
#[test]
fn a_passed_slicer_is_finished_with_its_pr() {
    let e = sliced();
    assert_eq!(
        steps(vec![e.clone()]),
        vec![Step::Finish {
            item: e.item,
            run: rid(1)
        }]
    );
}

// AC: TU-05.6
#[test]
fn an_open_slicing_pr_is_reviewed() {
    let e = sliced().pr(5, 1, PrState::Open, None);
    assert_eq!(
        steps(vec![e.clone()]),
        vec![Step::ReviewSlicing {
            epic: e.item,
            pr: 5
        }]
    );
}

// AC: TU-05.6
#[test]
fn an_approved_slicing_pr_merges_with_auto_and_waits_with_review() {
    let e = sliced().pr(5, 1, PrState::Open, Some(SlicingVerdict::Approved));
    assert_eq!(
        steps(vec![e.clone()]),
        vec![Step::MergeSlicing {
            epic: e.item.clone(),
            pr: 5
        }]
    );
    // With `review` Loom waits for Jann: it only polls the PR to see his merge or his closing.
    let review = e.clone().with(|i| i.slicing = SlicingMode::Review);
    assert_eq!(
        steps(vec![review]),
        vec![Step::PollPr {
            item: e.item.clone(),
            pr: 5
        }]
    );
}

// AC: TU-05.6
#[test]
fn a_merged_slicing_pr_makes_the_epic_active_and_queues_its_stories() {
    let e = sliced().pr(
        5,
        1,
        PrState::Merged { commit: None },
        Some(SlicingVerdict::Approved),
    );
    let s1 = story("S1", "E");
    let s2 = story("S2", "E");
    let cause = Cause::SlicingMerged { pr: 5 };
    assert_eq!(
        steps(vec![s1.clone(), e.clone(), s2.clone()]),
        vec![
            mv(&e.item, Target::Epic(EpicState::Active), cause.clone()),
            queue(&s1.item, cause.clone()),
            queue(&s2.item, cause),
        ]
    );
    // Jann's merge of a `review` slicing, without a verdict, moves it the same way.
    let by_jann = sliced().with(|i| i.slicing = SlicingMode::Review).pr(
        5,
        1,
        PrState::Merged { commit: None },
        None,
    );
    assert_eq!(
        steps(vec![by_jann])[0],
        mv(
            &e.item,
            Target::Epic(EpicState::Active),
            Cause::SlicingMerged { pr: 5 }
        )
    );
}

#[test]
fn a_returned_or_closed_slicing_is_sliced_again_at_most_twice_more() {
    let returned = || {
        Some(SlicingVerdict::Returned {
            reasons: vec!["too coarse".to_owned()],
        })
    };
    let once = sliced().pr(5, 1, PrState::Open, returned());
    assert_eq!(
        steps(vec![once.clone()]),
        vec![Step::Retry {
            item: once.item.clone(),
            role: Role::Slicer,
            failed: rid(1)
        }]
    );
    let closed = sliced().pr(5, 1, PrState::Closed, None);
    assert!(matches!(
        steps(vec![closed]).as_slice(),
        [Step::Retry { .. }]
    ));
    let third = epic("E")
        .epic_at(EpicStatus::Slicing)
        .run(1, Role::Slicer, 1, RunOutcome::Passed)
        .run(2, Role::Slicer, 2, RunOutcome::Passed)
        .run(3, Role::Slicer, 3, RunOutcome::Passed)
        .pr(9, 3, PrState::Open, returned());
    let got = steps(vec![third]);
    assert!(
        matches!(got.as_slice(), [Step::Block { runs, .. }] if *runs == vec![rid(1), rid(2), rid(3)]),
        "{got:?}"
    );
}

#[test]
fn an_escalated_slicing_blocks() {
    let e = sliced().pr(
        5,
        1,
        PrState::Open,
        Some(SlicingVerdict::Escalated {
            reason: "needs Jann".to_owned(),
        }),
    );
    let got = steps(vec![e]);
    assert!(
        matches!(got.as_slice(), [Step::Block { note, .. }] if note.contains("needs Jann")),
        "{got:?}"
    );
    let ran = epic("E")
        .epic_at(EpicStatus::Slicing)
        .run(1, Role::Slicer, 1, RunOutcome::Escalated);
    assert!(matches!(steps(vec![ran]).as_slice(), [Step::Block { .. }]));
}

// AC: TU-05.4
#[test]
fn a_slicer_is_retried_once_per_slicing() {
    let once = epic("E")
        .epic_at(EpicStatus::Slicing)
        .run(1, Role::Slicer, 1, failed("exit 1"));
    assert!(matches!(
        steps(vec![once.clone()]).as_slice(),
        [Step::Retry { .. }]
    ));
    let twice = once.run(2, Role::Slicer, 2, failed("exit 1"));
    assert!(matches!(
        steps(vec![twice]).as_slice(),
        [Step::Block { .. }]
    ));
    // A slicing returned by the decider starts a new count.
    let new_round = epic("E")
        .epic_at(EpicStatus::Slicing)
        .run(1, Role::Slicer, 1, failed("exit 1"))
        .run(2, Role::Slicer, 2, RunOutcome::Passed)
        .run(3, Role::Slicer, 3, failed("exit 1"));
    assert!(matches!(
        steps(vec![new_round]).as_slice(),
        [Step::Retry { .. }]
    ));
}

#[test]
fn a_changed_ready_epic_goes_back_to_intake() {
    for status in [
        EpicStatus::Active,
        EpicStatus::Done,
        EpicStatus::Blocked {
            from: EpicWork::Intake,
        },
    ] {
        let e = epic("E").epic_at(status).with(|i| i.changed = true);
        assert_eq!(steps(vec![e.clone()]), vec![intake("E")], "{status:?}");
        let paused = e.with(|i| i.mark = Mark::Paused);
        assert_eq!(steps(vec![paused]), vec![], "{status:?}");
    }
    // The state machine has no move from `slicing` to `intake`: the slicing finishes first.
    let slicing = epic("E")
        .epic_at(EpicStatus::Slicing)
        .with(|i| i.changed = true)
        .run(1, Role::Slicer, 1, RunOutcome::Running);
    assert_eq!(steps(vec![slicing]), vec![]);
}

#[test]
fn a_changed_blocked_epic_goes_to_intake_whatever_state_it_left() {
    for from in [EpicWork::Intake, EpicWork::Slicing, EpicWork::Active] {
        let status = EpicStatus::Blocked { from };
        let e = epic("E").epic_at(status).with(|i| i.changed = true);
        assert_eq!(steps(vec![e]), vec![intake("E")], "{from:?}");
        // The state machine allows the move the intake step makes.
        assert_eq!(
            EpicStatus::next(Some(status), EpicState::Intake),
            Ok(EpicStatus::Intake),
            "{from:?}"
        );
    }
}

#[test]
fn an_active_epic_whose_stories_all_merged_is_done() {
    let e = epic("E").epic_at(EpicStatus::Active);
    let s1 = story("S1", "E").story_at(StoryStatus::Merged);
    let s2 = story("S2", "E").story_at(StoryStatus::Merged);
    let dropped = story("S3", "E").with(|i| i.mark = Mark::Dropped);
    assert_eq!(
        steps(vec![e.clone(), s1.clone(), s2, dropped]),
        vec![mv(
            &e.item,
            Target::Epic(EpicState::Done),
            Cause::StoriesMerged
        )]
    );
    let open = story("S2", "E").story_at(StoryStatus::InReview);
    let got = steps(vec![e.clone(), s1, open]);
    assert!(
        !got.iter().any(|s| matches!(s, Step::Move { .. })),
        "{got:?}"
    );
    assert_eq!(steps(vec![e]), vec![]);
}

// Queueing looks at what is, not at the pass that activated the epic: a crash between the moves, a
// fixed plan error or a story that is no longer dropped still queues.
// AC: TU-05.1
#[test]
fn an_active_unchanged_ready_epic_queues_every_story_without_a_state() {
    let e = epic("E").epic_at(EpicStatus::Active);
    let merged = story("S1", "E").story_at(StoryStatus::Merged);
    let new = story("S2", "E");
    let paused = story("S3", "E").with(|i| i.mark = Mark::Paused);
    let dropped = story("S4", "E").with(|i| i.mark = Mark::Dropped);
    let stories = [merged, new.clone(), paused.clone(), dropped];
    let all = |e: &crate::reconcile::ItemFacts| {
        std::iter::once(e.clone())
            .chain(stories.iter().cloned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        steps(all(&e)),
        vec![
            queue(&new.item, Cause::IntakeAccepted),
            queue(&paused.item, Cause::IntakeAccepted),
        ]
    );
    // A paused epic queues nothing, and a changed one is taken in first.
    assert_eq!(
        steps(all(&e.clone().with(|i| i.mark = Mark::Paused))),
        vec![]
    );
    assert_eq!(steps(all(&e.with(|i| i.changed = true))), vec![intake("E")]);
}

// AC: TU-05.6
#[test]
fn an_epic_with_stories_left_out_for_plan_errors_is_neither_sliced_nor_done() {
    let taken_in = epic("E").epic_at(EpicStatus::Intake).with(|i| {
        i.intake = Some(IntakeVerdict::Accepted);
        i.stories_left_out = true;
    });
    assert_eq!(
        steps(vec![taken_in.clone()]),
        vec![mv(
            &taken_in.item,
            Target::Epic(EpicState::Active),
            Cause::IntakeAccepted
        )]
    );
    let active = epic("E")
        .epic_at(EpicStatus::Active)
        .with(|i| i.stories_left_out = true);
    let merged = story("S1", "E").story_at(StoryStatus::Merged);
    assert_eq!(steps(vec![active, merged]), vec![]);
}

// AC: TU-05.6
#[test]
fn with_review_a_slicing_pr_jann_closed_is_sliced_again_and_one_not_yet_reviewed_is_reviewed() {
    let review = |e: crate::reconcile::ItemFacts| e.with(|i| i.slicing = SlicingMode::Review);
    let closed = review(sliced().pr(5, 1, PrState::Closed, Some(SlicingVerdict::Approved)));
    assert!(matches!(
        steps(vec![closed]).as_slice(),
        [Step::Retry { .. }]
    ));
    let fresh = review(sliced().pr(5, 1, PrState::Open, None));
    assert!(matches!(
        steps(vec![fresh]).as_slice(),
        [Step::ReviewSlicing { .. }]
    ));
}

// A story that comes back after its epic was done (no longer dropped) is work again: the epic is
// taken in once more, which queues it.
// AC: TU-05.1
#[test]
fn a_done_epic_with_a_story_that_never_ran_goes_through_intake_again() {
    let e = epic("E").epic_at(EpicStatus::Done);
    let merged = story("S1", "E").story_at(StoryStatus::Merged);
    let back = story("S2", "E");
    assert_eq!(
        steps(vec![e.clone(), merged.clone(), back.clone()]),
        vec![intake("E")]
    );
    let dropped = back.clone().with(|i| i.mark = Mark::Dropped);
    assert_eq!(steps(vec![e.clone(), merged.clone(), dropped]), vec![]);
    let paused = e.with(|i| i.mark = Mark::Paused);
    assert_eq!(steps(vec![paused, merged, back]), vec![]);
}

// Jann paused or dropped the epic after the decider approved its slicing: Loom merges nothing, and
// only looks whether he merged or closed the PR himself.
// AC: TU-05.6
#[test]
fn an_approved_slicing_pr_of_an_epic_that_is_not_ready_is_not_merged() {
    for mark in [Mark::Paused, Mark::Dropped] {
        let e = sliced()
            .pr(5, 1, PrState::Open, Some(SlicingVerdict::Approved))
            .with(|i| i.mark = mark);
        assert_eq!(
            steps(vec![e.clone()]),
            vec![Step::PollPr {
                item: e.item,
                pr: 5
            }],
            "{mark:?}"
        );
    }
}

// AC: TU-05.4, TU-05.6
#[test]
fn a_slicer_that_is_not_settled_is_settled_before_anything_else() {
    let e = epic("E")
        .epic_at(EpicStatus::Slicing)
        .run(1, Role::Slicer, 1, RunOutcome::Unsettled);
    let want = Step::Settle {
        item: e.item.clone(),
        run: rid(1),
    };
    assert_eq!(steps(vec![e]), vec![want]);
}
