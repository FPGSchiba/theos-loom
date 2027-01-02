//! Rows of §5.3 for stories, and the arms of R-e.

use super::{With, backlog, facts, failed, hold, rid, steps, story};
use crate::component::{ComponentStatus, PauseCause, RunPurpose};
use crate::decider::IntakeVerdict;
use crate::fault::Place;
use crate::kit::Role;
use crate::reconcile::holds::StepKind;
use crate::reconcile::{Facts, Mark, NotCounted, PrState, RunOutcome, Step, next_steps};
use crate::state::{Cause, StoryState, StoryStatus, StoryWork, Target};

fn start(key: &str, role: Role, attempt: u8) -> Step {
    Step::StartRun {
        item: story(key, "E").item,
        role,
        attempt,
    }
}

fn drift() -> ComponentStatus {
    ComponentStatus::Active.with(PauseCause::Drift {
        rules: ["R3".to_owned()].into(),
    })
}

fn not_counted(why: NotCounted) -> RunOutcome {
    RunOutcome::NotCounted { why }
}

// AC: TU-05.1
#[test]
fn a_queued_story_free_to_start_gets_its_refiner() {
    let s = story("S1", "E").story_at(StoryStatus::Queued);
    assert_eq!(steps(vec![s]), vec![start("S1", Role::Refiner, 1)]);
}

#[test]
fn a_queued_story_waits_for_its_dependencies() {
    let s = story("S1", "E")
        .story_at(StoryStatus::Queued)
        .with(|i| i.waits_for = vec!["S0".to_owned()]);
    assert_eq!(steps(vec![s]), vec![]);
}

#[test]
fn a_queued_story_waits_while_its_component_may_not_start_it() {
    let paused = story("S1", "E")
        .story_at(StoryStatus::Queued)
        .with(|i| i.component = ComponentStatus::Active.with(PauseCause::Jann));
    assert_eq!(steps(vec![paused]), vec![]);
    let drifted = story("S1", "E")
        .story_at(StoryStatus::Queued)
        .with(|i| i.component = drift());
    assert_eq!(steps(vec![drifted.clone()]), vec![]);
    let compliance = drifted.with(|i| i.purpose = RunPurpose::Compliance);
    assert_eq!(steps(vec![compliance]), vec![start("S1", Role::Refiner, 1)]);
}

#[test]
fn max_runs_counts_running_runs_and_the_starts_of_this_pass() {
    let a = story("S1", "E").story_at(StoryStatus::Queued);
    let b = story("S2", "E").story_at(StoryStatus::Queued);
    // Given out of order: the pass is ordered by key, and the second start is over the limit.
    assert_eq!(
        steps(vec![b.clone(), a.clone()]),
        vec![start("S1", Role::Refiner, 1)]
    );
    let mut busy = facts(vec![a.clone(), b.clone()]);
    busy.running = 1;
    assert_eq!(next_steps(&busy), vec![]);
    let mut two = facts(vec![a, b]);
    two.max_runs = 2;
    assert_eq!(
        next_steps(&two),
        vec![start("S1", Role::Refiner, 1), start("S2", Role::Refiner, 1)]
    );
}

#[test]
fn a_paused_or_dropped_story_gets_no_run() {
    for mark in [Mark::Paused, Mark::Dropped] {
        let s = story("S1", "E")
            .story_at(StoryStatus::Queued)
            .with(|i| i.mark = mark);
        assert_eq!(steps(vec![s]), vec![], "{mark:?}");
    }
}

// AC: TU-05.1
#[test]
fn a_running_refiner_is_left_alone() {
    let s = story("S1", "E").story_at(StoryStatus::Refining).run(
        1,
        Role::Refiner,
        1,
        RunOutcome::Running,
    );
    assert_eq!(steps(vec![s]), vec![]);
}

// AC: TU-05.1
#[test]
fn a_passed_refiner_is_finished() {
    let s = story("S1", "E").story_at(StoryStatus::Refining).run(
        1,
        Role::Refiner,
        1,
        RunOutcome::Passed,
    );
    assert_eq!(
        steps(vec![s.clone()]),
        vec![Step::Finish {
            item: s.item,
            run: rid(1)
        }]
    );
}

#[test]
fn an_escalated_refiner_is_finished_and_its_finish_blocks_the_story() {
    // One step: the finish pushes the checkpoint and then blocks the story itself (R-g, R-e), so
    // the reconciler never needs a second step for the item in the same pass.
    let s = story("S1", "E").story_at(StoryStatus::Refining).run(
        1,
        Role::Refiner,
        1,
        RunOutcome::Escalated,
    );
    assert_eq!(
        steps(vec![s.clone()]),
        vec![Step::Finish {
            item: s.item,
            run: rid(1)
        }]
    );
}

// AC: TU-05.4
#[test]
fn a_first_failure_is_retried() {
    let s = story("S1", "E").story_at(StoryStatus::Refining).run(
        1,
        Role::Refiner,
        1,
        failed("check failed"),
    );
    assert_eq!(
        steps(vec![s.clone()]),
        vec![Step::Retry {
            item: s.item,
            role: Role::Refiner,
            failed: rid(1)
        }]
    );
}

// AC: TU-05.4
#[test]
fn a_second_failure_of_the_same_step_blocks_naming_both_runs() {
    let s = story("S1", "E")
        .story_at(StoryStatus::Refining)
        .run(1, Role::Refiner, 1, failed("check failed"))
        .run(2, Role::Refiner, 2, failed("cap: wall time"));
    let got = steps(vec![s.clone()]);
    let [Step::Block { item, runs, note }] = got.as_slice() else {
        panic!("{got:?}");
    };
    assert_eq!(*item, s.item);
    assert_eq!(*runs, vec![rid(1), rid(2)]);
    for part in [
        rid(1).to_string(),
        rid(2).to_string(),
        "check failed".to_owned(),
        "cap: wall time".to_owned(),
    ] {
        assert!(note.contains(&part), "{note} lacks {part}");
    }
}

// AC: TU-05.4
#[test]
fn a_refiner_that_needed_its_retry_leaves_the_implementer_one_retry() {
    let s = story("S1", "E")
        .story_at(StoryStatus::Implementing)
        .run(1, Role::Refiner, 1, failed("check failed"))
        .run(2, Role::Refiner, 2, RunOutcome::Passed)
        .run(3, Role::Implementer, 1, failed("no PR"));
    assert_eq!(
        steps(vec![s.clone()]),
        vec![Step::Retry {
            item: s.item,
            role: Role::Implementer,
            failed: rid(3)
        }]
    );
}

#[test]
fn a_retry_waits_for_a_free_slot_and_a_component_that_may_start() {
    let s = story("S1", "E").story_at(StoryStatus::Refining).run(
        1,
        Role::Refiner,
        1,
        failed("check failed"),
    );
    let mut busy = facts(vec![s.clone()]);
    busy.running = 1;
    assert_eq!(next_steps(&busy), vec![]);
    let paused = s.with(|i| i.component = ComponentStatus::Active.with(PauseCause::RedMain));
    assert_eq!(steps(vec![paused]), vec![]);
}

// AC: TU-05.4
#[test]
fn a_rate_limited_run_starts_again_with_its_attempt_once_the_limit_resets() {
    let limited = |resets_at| {
        story("S1", "E").story_at(StoryStatus::Refining).run(
            2,
            Role::Refiner,
            2,
            not_counted(NotCounted::RateLimited { resets_at }),
        )
    };
    // `facts` sets the time to 1000.
    assert_eq!(steps(vec![limited(Some(1001))]), vec![]);
    assert_eq!(
        steps(vec![limited(Some(1000))]),
        vec![start("S1", Role::Refiner, 2)]
    );
    assert_eq!(
        steps(vec![limited(None)]),
        vec![start("S1", Role::Refiner, 2)]
    );
}

// AC: TU-05.4
#[test]
fn no_run_starts_before_the_account_s_rate_limit_resets_and_then_one_tries() {
    let limited = story("S1", "E").story_at(StoryStatus::Refining).run(
        1,
        Role::Refiner,
        1,
        not_counted(NotCounted::RateLimited { resets_at: None }),
    );
    let queued = story("S2", "E").story_at(StoryStatus::Queued);
    let until = |at| vec![hold(Place::Claude, StepKind::Start, Some(at))];
    let mut f = facts(vec![limited, queued.clone()]);
    f.max_runs = 5;
    // `facts` sets the time to 1000.
    f.holds = until(1001);
    assert_eq!(next_steps(&f), vec![]);
    f.holds = until(1000);
    assert_eq!(next_steps(&f), vec![start("S1", Role::Refiner, 1)]);
    // Its worker answers, so the hold is gone and the others follow.
    f.holds = Vec::new();
    assert_eq!(
        next_steps(&f),
        vec![start("S1", Role::Refiner, 1), start("S2", Role::Refiner, 1)]
    );
    // Steps that start no run go on meanwhile.
    let passed = story("S3", "E").story_at(StoryStatus::Refining).run(
        3,
        Role::Refiner,
        1,
        RunOutcome::Passed,
    );
    let mut f = facts(vec![queued, passed.clone()]);
    f.holds = until(2000);
    assert_eq!(
        next_steps(&f),
        vec![Step::Finish {
            item: passed.item,
            run: rid(3)
        }]
    );
}

// AC: TU-05.4
#[test]
fn nothing_starts_while_the_sign_in_is_failing_until_a_restart_tries_again() {
    let s = story("S1", "E").story_at(StoryStatus::Implementing).run(
        1,
        Role::Implementer,
        1,
        not_counted(NotCounted::AuthFailed),
    );
    let queued = story("S2", "E").story_at(StoryStatus::Queued);
    let mut failing = facts(vec![s.clone(), queued]);
    // No next try: only a restart makes it due.
    failing.holds = vec![hold(Place::Claude, StepKind::Start, None)];
    failing.max_runs = 5;
    failing.now = i64::MAX;
    assert_eq!(next_steps(&failing), vec![]);
    // After a restart with a fixed token, the run starts again without using its retry.
    failing.holds[0].next_try = Some(1000);
    assert_eq!(
        next_steps(&failing),
        vec![start("S1", Role::Implementer, 1)]
    );
}

// AC: TU-05.4
#[test]
fn a_run_loom_stopped_starts_again_without_using_the_retry() {
    let s = story("S1", "E")
        .story_at(StoryStatus::Refining)
        .run(1, Role::Refiner, 1, failed("check failed"))
        .run(2, Role::Refiner, 2, not_counted(NotCounted::Interrupted));
    assert_eq!(steps(vec![s]), vec![start("S1", Role::Refiner, 2)]);
}

// AC: TU-05.4
#[test]
fn a_run_that_loom_s_fault_ended_starts_again_with_its_attempt() {
    let s = story("S1", "E")
        .story_at(StoryStatus::Refining)
        .run(1, Role::Refiner, 1, failed("check failed"))
        .run(
            2,
            Role::Refiner,
            2,
            not_counted(NotCounted::Fault {
                place: Place::Claude,
            }),
        );
    assert_eq!(steps(vec![s]), vec![start("S1", Role::Refiner, 2)]);
}

// AC: TU-05.4
#[test]
fn uncounted_ends_do_not_count_toward_the_two_failures() {
    let s = story("S1", "E")
        .story_at(StoryStatus::Refining)
        .run(1, Role::Refiner, 1, not_counted(NotCounted::Interrupted))
        .run(2, Role::Refiner, 1, failed("check failed"));
    assert_eq!(
        steps(vec![s.clone()]),
        vec![Step::Retry {
            item: s.item,
            role: Role::Refiner,
            failed: rid(2)
        }]
    );
}

#[test]
fn a_working_story_without_its_run_starts_it() {
    // Moved to `refining`, then Loom stopped before the run was recorded.
    let s = story("S1", "E").story_at(StoryStatus::Refining);
    assert_eq!(steps(vec![s]), vec![start("S1", Role::Refiner, 1)]);
}

// AC: TU-05.1
#[test]
fn a_refined_story_gets_a_fresh_implementer() {
    let s = story("S1", "E").story_at(StoryStatus::Refined).run(
        1,
        Role::Refiner,
        1,
        RunOutcome::Passed,
    );
    assert_eq!(
        steps(vec![s.clone()]),
        vec![start("S1", Role::Implementer, 1)]
    );
    let mut busy = facts(vec![s]);
    busy.running = 1;
    assert_eq!(next_steps(&busy), vec![]);
}

// AC: TU-05.1
#[test]
fn a_passed_implementer_is_finished() {
    let s = story("S1", "E")
        .story_at(StoryStatus::Implementing)
        .run(1, Role::Refiner, 1, RunOutcome::Passed)
        .run(2, Role::Implementer, 1, RunOutcome::Passed);
    assert_eq!(
        steps(vec![s.clone()]),
        vec![Step::Finish {
            item: s.item,
            run: rid(2)
        }]
    );
}

#[test]
fn an_escalated_implementer_blocks() {
    let s = story("S1", "E").story_at(StoryStatus::Implementing).run(
        2,
        Role::Implementer,
        1,
        RunOutcome::Escalated,
    );
    let got = steps(vec![s]);
    assert!(
        matches!(got.as_slice(), [Step::Block { runs, .. }] if *runs == vec![rid(2)]),
        "{got:?}"
    );
}

// AC: TU-05.1
#[test]
fn a_story_in_review_polls_its_pr() {
    let s = story("S1", "E")
        .story_at(StoryStatus::InReview)
        .pr(7, 2, PrState::Open, None);
    assert_eq!(
        steps(vec![s.clone()]),
        vec![Step::PollPr {
            item: s.item,
            pr: 7
        }]
    );
}

#[test]
fn a_merged_pr_merges_the_story_and_a_closed_one_blocks_it() {
    let merged = story("S1", "E").story_at(StoryStatus::InReview).pr(
        7,
        2,
        PrState::Merged {
            commit: Some("abc".to_owned()),
        },
        None,
    );
    assert_eq!(
        steps(vec![merged.clone()]),
        vec![Step::Move {
            item: merged.item,
            to: Target::Story(StoryState::Merged),
            cause: Cause::PrMerged {
                pr: 7,
                commit: Some("abc".to_owned())
            }
        }]
    );
    let closed = story("S1", "E")
        .story_at(StoryStatus::InReview)
        .pr(7, 2, PrState::Closed, None);
    let got = steps(vec![closed]);
    assert!(
        matches!(got.as_slice(), [Step::Block { runs, note, .. }] if *runs == vec![rid(2)] && note.contains("#7")),
        "{got:?}"
    );
    let lost = story("S1", "E").story_at(StoryStatus::InReview);
    assert!(matches!(steps(vec![lost]).as_slice(), [Step::Block { .. }]));
}

#[test]
fn blocked_and_merged_stories_wait() {
    let blocked = story("S1", "E").story_at(StoryStatus::Blocked {
        from: StoryWork::Refining,
    });
    let merged = story("S2", "E").story_at(StoryStatus::Merged);
    assert_eq!(steps(vec![blocked, merged]), vec![]);
}

#[test]
fn a_new_ready_backlog_story_is_taken_in() {
    let s = backlog("B1");
    assert_eq!(
        steps(vec![s.clone()]),
        vec![Step::IntakeStory {
            story: s.item.clone()
        }]
    );
    let paused = s.with(|i| i.mark = Mark::Paused);
    assert_eq!(steps(vec![paused]), vec![]);
}

#[test]
fn an_accepted_backlog_story_is_queued() {
    for verdict in [
        IntakeVerdict::Accepted,
        IntakeVerdict::AcceptedWithNotes {
            notes: "n".to_owned(),
        },
    ] {
        let s = backlog("B1").with(|i| i.intake = Some(verdict));
        assert_eq!(
            steps(vec![s.clone()]),
            vec![Step::Move {
                item: s.item,
                to: Target::Story(StoryState::Queued),
                cause: Cause::IntakeAccepted
            }]
        );
    }
}

#[test]
fn a_backlog_story_whose_intake_is_not_accepted_is_blocked_in_one_step() {
    // The block step queues the story first (a story has no state before `queued`, R-w).
    for (verdict, says) in [
        (
            IntakeVerdict::Questions {
                questions: vec!["which API?".to_owned()],
            },
            "which API?",
        ),
        (
            IntakeVerdict::Escalated {
                reason: "too big".to_owned(),
            },
            "too big",
        ),
    ] {
        let s = backlog("B1").with(|i| i.intake = Some(verdict));
        let got = steps(vec![s.clone()]);
        let [Step::Block { item, runs, note }] = got.as_slice() else {
            panic!("{got:?}");
        };
        assert_eq!(*item, s.item);
        assert_eq!(*runs, vec![]);
        assert!(note.contains(says), "{note}");
    }
}

#[test]
fn a_backlog_story_changed_after_its_intake_is_taken_in_again() {
    let s = backlog("B1").with(|i| {
        i.intake = Some(IntakeVerdict::Accepted);
        i.changed = true;
    });
    assert_eq!(
        steps(vec![s.clone()]),
        vec![Step::IntakeStory { story: s.item }]
    );
}

#[test]
fn a_story_of_an_epic_without_a_state_waits_for_its_epic() {
    assert_eq!(steps(vec![story("S1", "E")]), vec![]);
}

// Finished work is judged before anything else of the story happens, and it takes no slot and needs
// no permission to start a run.
// AC: TU-05.4
#[test]
fn a_run_that_is_not_settled_is_settled_and_nothing_else() {
    for (status, role) in [
        (StoryStatus::Refining, Role::Refiner),
        (StoryStatus::Implementing, Role::Implementer),
    ] {
        let s = story("S1", "E")
            .story_at(status)
            .run(1, role, 1, failed("no"))
            .run(2, role, 2, RunOutcome::Unsettled);
        let want = vec![Step::Settle {
            item: s.item.clone(),
            run: rid(2),
        }];
        let no_slot = Facts {
            running: 1,
            ..facts(vec![s.clone()])
        };
        assert_eq!(next_steps(&no_slot), want, "{role}");
        for mark in [Mark::Paused, Mark::Dropped] {
            let left = s.clone().with(|i| i.mark = mark);
            assert_eq!(steps(vec![left]), want, "{role} {mark:?}");
        }
        let drifted = s.clone().with(|i| i.component = drift());
        assert_eq!(steps(vec![drifted]), want, "{role}");
        // Neither starts a run nor asks the decider.
        for place in [Place::Claude, Place::Decider] {
            let held = Facts {
                holds: vec![hold(place.clone(), StepKind::Start, None)],
                ..facts(vec![s.clone()])
            };
            assert_eq!(next_steps(&held), want, "{role} {place}");
        }
    }
}
