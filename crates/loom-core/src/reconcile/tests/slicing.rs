//! At most one slicing at a time per planning repo: two slicers would number their stories from the
//! same tree and hand out the same keys.

use super::{With, epic, facts, failed};
use crate::decider::SlicingVerdict;
use crate::kit::Role;
use crate::reconcile::{Facts, ItemFacts, Mark, PrState, RunOutcome, SlicingHolder, Step, Waiting};
use crate::reconcile::{decide, next_steps};
use crate::state::{Cause, EpicState, EpicStatus, EpicWork, Target};

const BLOCKED: EpicStatus = EpicStatus::Blocked {
    from: EpicWork::Slicing,
};

/// The pass over `items` with places for more than one run.
fn wide(items: Vec<ItemFacts>) -> Facts {
    Facts {
        max_runs: 4,
        ..facts(items)
    }
}

fn slicing(key: &str) -> ItemFacts {
    epic(key).epic_at(EpicStatus::Slicing)
}

fn passed(e: ItemFacts) -> ItemFacts {
    e.run(1, Role::Slicer, 1, RunOutcome::Passed)
}

fn starts(key: &str) -> Step {
    Step::StartRun {
        item: epic(key).item,
        role: Role::Slicer,
        attempt: 1,
    }
}

const APPROVED: Option<SlicingVerdict> = Some(SlicingVerdict::Approved);

fn waits(key: &str, holder: &str, pr: Option<u64>) -> Waiting {
    Waiting {
        epic: epic(key).item,
        holder: SlicingHolder {
            epic: holder.to_owned(),
            pr,
        },
    }
}

// AC: TU-05.6
#[test]
fn two_epics_to_slice_are_sliced_one_after_the_other() {
    let got = decide(&wide(vec![slicing("F"), slicing("E")]));
    assert_eq!(got.steps, vec![starts("E")]);
    assert_eq!(got.waiting, vec![waits("F", "E", None)]);
}

// AC: TU-05.6
#[test]
fn a_slicing_holds_the_others_back_until_its_pr_is_merged_or_closed() {
    let open = |e: ItemFacts| passed(e).pr(5, 1, PrState::Open, APPROVED);
    // Whichever of the two comes first in the pass.
    for key in ["A", "Z"] {
        let out = [
            (
                slicing(key).run(1, Role::Slicer, 1, RunOutcome::Running),
                None,
            ),
            (slicing(key).with(|i| i.in_flight = true), None),
            (
                slicing(key).run(1, Role::Slicer, 1, RunOutcome::Unsettled),
                None,
            ),
            (passed(slicing(key)), None),
            (passed(slicing(key)).pr(5, 1, PrState::Open, None), Some(5)),
            (open(slicing(key)), Some(5)),
            (open(slicing(key)).with(|i| i.mark = Mark::Dropped), Some(5)),
            (open(epic(key).epic_at(BLOCKED)), Some(5)),
            // Taken in again, its old PR still open.
            (open(epic(key).epic_at(EpicStatus::Active)), Some(5)),
        ];
        for (holder, pr) in out {
            let got = decide(&wide(vec![holder.clone(), slicing("M")]));
            assert!(!got.steps.contains(&starts("M")), "{holder:?}");
            assert_eq!(got.waiting, vec![waits("M", key, pr)], "{holder:?}");
        }
    }
}

// AC: TU-05.6
#[test]
fn a_slicing_that_is_over_holds_nobody_back() {
    let merged = PrState::Merged { commit: None };
    for key in ["A", "Z"] {
        let over = [
            passed(epic(key).epic_at(EpicStatus::Active)).pr(5, 1, merged.clone(), APPROVED),
            passed(epic(key).epic_at(BLOCKED)).pr(5, 1, PrState::Closed, APPROVED),
            // Refused before a PR was made, or failed: nothing of it is out.
            passed(epic(key).epic_at(BLOCKED)),
            epic(key)
                .epic_at(BLOCKED)
                .run(1, Role::Slicer, 1, RunOutcome::Unsettled),
            slicing(key)
                .run(1, Role::Slicer, 1, failed("exit 1"))
                .with(|i| i.mark = Mark::Paused),
        ];
        for holder in over {
            let got = decide(&wide(vec![holder.clone(), slicing("M")]));
            assert!(got.steps.contains(&starts("M")), "{holder:?}: {got:?}");
            assert_eq!(got.waiting, vec![], "{holder:?}");
        }
    }
}

// The next slicer of an epic removes what its last slicing left; it does not wait for itself.
// AC: TU-05.6
#[test]
fn an_epic_does_not_wait_for_its_own_leftovers() {
    let e = slicing("E").pr(5, 99, PrState::Open, APPROVED);
    assert_eq!(next_steps(&wide(vec![e])), vec![starts("E")]);
}

// Nobody else looks at a slicing PR whose epic is blocked or taken in again, and others wait for
// its end.
#[test]
fn an_open_slicing_pr_whose_epic_has_no_other_step_is_polled() {
    for status in [BLOCKED, EpicStatus::Active, EpicStatus::Done] {
        let e = epic("E").epic_at(status).pr(5, 1, PrState::Open, APPROVED);
        let poll = Step::PollPr {
            item: e.item.clone(),
            pr: 5,
        };
        assert_eq!(next_steps(&wide(vec![e.clone()])), vec![poll], "{status:?}");
        // One step at most per item: what Jann changed comes first.
        assert_eq!(
            next_steps(&wide(vec![e.clone().with(|i| i.changed = true)])),
            vec![Step::IntakeEpic { epic: e.item }],
            "{status:?}"
        );
    }
}

// Jann answered an escalated slicing by merging its PR: the epic goes on from where it was blocked.
#[test]
fn a_blocked_epic_whose_slicing_pr_was_merged_goes_on() {
    let merged = PrState::Merged { commit: None };
    let e = passed(epic("E").epic_at(BLOCKED)).pr(5, 1, merged, APPROVED);
    let on = Step::Move {
        item: e.item.clone(),
        to: Target::Epic(EpicState::Slicing),
        cause: Cause::SlicingMerged { pr: 5 },
    };
    assert_eq!(next_steps(&facts(vec![e])), vec![on]);
    assert_eq!(
        EpicStatus::next(Some(BLOCKED), EpicState::Slicing),
        Ok(EpicStatus::Slicing)
    );
}
