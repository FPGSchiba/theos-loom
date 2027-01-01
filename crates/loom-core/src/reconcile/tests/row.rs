//! An item whose runs Loom ends in a row waits longer each time, and is never blocked (spec P05
//! §11.5).

use super::{With, epic, facts, failed, hold, rid, story};
use crate::component::{ComponentStatus, PauseCause};
use crate::fault::Place;
use crate::kit::Role;
use crate::reconcile::holds::StepKind;
use crate::reconcile::{
    Decision, Facts, ItemFacts, Later, Mark, NotCounted, RunOutcome, Step, decide,
};
use crate::state::{EpicStatus, ItemKind, StoryStatus};

const HOUR: i64 = 3600;

fn not_counted(why: NotCounted) -> RunOutcome {
    RunOutcome::NotCounted { why }
}

fn interrupted() -> RunOutcome {
    not_counted(NotCounted::Interrupted)
}

fn fault() -> RunOutcome {
    not_counted(NotCounted::Fault {
        place: Place::Claude,
    })
}

fn limited(resets_at: Option<i64>) -> RunOutcome {
    not_counted(NotCounted::RateLimited { resets_at })
}

/// A refining story with these runs, each ended at 900 after its worker had begun.
fn refining(runs: Vec<RunOutcome>) -> ItemFacts {
    (1..)
        .zip(runs)
        .fold(story("S1", "E").story_at(StoryStatus::Refining), |s, r| {
            s.run(r.0, Role::Refiner, 1, r.1)
        })
}

fn at(now: i64, item: ItemFacts) -> Decision {
    decide(&Facts {
        now,
        ..facts(vec![item])
    })
}

/// Whether the pass at `now` starts the item's run again with its attempt.
fn starts(now: i64, item: &ItemFacts) -> bool {
    let got = at(now, item.clone());
    match got.steps.as_slice() {
        [Step::StartRun { attempt: 1, .. }] => {
            assert_eq!(got.later, []);
            true
        }
        [] => {
            assert_eq!(got.later.len(), 1);
            false
        }
        other => panic!("{other:?}"),
    }
}

// Nothing can unblock a story, so a cause that stays costs time and never blocks.
// AC: TU-05.4
#[test]
fn a_row_of_runs_loom_ended_waits_longer_each_time_and_never_blocks() {
    let hours = [0, 0, 1, 2, 4, 8, 16, 24, 24, 24];
    for (row, wait) in (1..).zip(hours) {
        let s = refining(vec![interrupted(); row]);
        let until = 900 + wait * HOUR;
        assert!(starts(until, &s), "{row} runs at {until}");
        if wait > 0 {
            assert!(!starts(until - 1, &s), "{row} runs before {until}");
        }
    }
    let got = at(1000, refining(vec![interrupted(); 3]));
    let [Later { item, until, what }] = got.later.as_slice() else {
        panic!("{got:?}");
    };
    assert_eq!(item.key, "S1");
    assert_eq!(*until, 900 + HOUR);
    assert!(
        what.contains('3') && what.contains(&rid(3).to_string()),
        "{what}"
    );
}

// AC: TU-05.4
#[test]
fn the_row_counts_what_cost_a_run_and_a_known_reset_neither_counts_nor_breaks_it() {
    let waits = |runs: Vec<RunOutcome>| !starts(1000, &refining(runs));
    // Loom's faults, lost data and limits without a reset count alike.
    assert!(waits(vec![fault(), interrupted(), limited(None)]));
    // A known reset (long past) is skipped over, wherever it is.
    for n in 0..=2 {
        let mut two = vec![fault(), fault()];
        two.insert(n, limited(Some(950)));
        assert!(!waits(two), "{n}");
    }
    for n in 0..=3 {
        let mut three = vec![fault(), fault(), fault()];
        three.insert(n, limited(Some(950)));
        assert!(waits(three), "{n}");
    }
    // The worker's own end breaks the row.
    let passed = RunOutcome::Passed;
    for own in [failed("no"), passed, RunOutcome::Escalated] {
        let runs = vec![fault(), fault(), own, fault(), fault()];
        assert!(!waits(runs));
    }
}

// Nothing was paid for it: its hold's gaps are the only wait.
// AC: TU-05.4
#[test]
fn a_run_whose_worker_never_began_does_not_count() {
    let idle = |runs: Vec<RunOutcome>| {
        refining(runs).with(|i| i.runs.iter_mut().for_each(|r| r.worked = false))
    };
    for why in [
        NotCounted::Interrupted,
        NotCounted::AuthFailed,
        NotCounted::Fault { place: Place::Host },
    ] {
        assert!(starts(1000, &idle(vec![not_counted(why); 9])));
    }
    // But a limit without a known reset always does (spec §11.5).
    assert!(!starts(1000, &idle(vec![limited(None); 3])));
    // The wait runs from the last run that counts.
    let mut s = refining(vec![fault(); 4]);
    s.runs[3].worked = false;
    s.runs[3].ended_at = Some(9000);
    assert!(starts(9001, &s));
}

// AC: TU-05.4
#[test]
fn a_rested_item_keeps_its_attempt() {
    let s = story("S1", "E")
        .story_at(StoryStatus::Refining)
        .run(1, Role::Refiner, 1, failed("no"))
        .run(2, Role::Refiner, 2, fault())
        .run(3, Role::Refiner, 2, fault())
        .run(4, Role::Refiner, 2, fault());
    assert_eq!(at(1000, s.clone()).steps, []);
    let got = at(900 + HOUR, s);
    assert!(
        matches!(got.steps.as_slice(), [Step::StartRun { attempt: 2, .. }]),
        "{got:?}"
    );
}

// AC: TU-05.4, TU-05.6
#[test]
fn a_slicer_s_row_waits_too() {
    let mut e = epic("E").epic_at(EpicStatus::Slicing);
    for n in 1..=3 {
        e = e.run(n, Role::Slicer, 1, interrupted());
    }
    assert!(!starts(1000, &e));
    assert!(starts(900 + HOUR, &e));
}

#[test]
fn an_item_that_may_not_start_anyway_is_not_said_to_wait() {
    let rested = || refining(vec![fault(); 3]);
    let paused = rested().with(|i| i.mark = Mark::Paused);
    let stopped = rested().with(|i| i.component = ComponentStatus::Active.with(PauseCause::Jann));
    for s in [paused, stopped] {
        let got = at(1000, s);
        assert_eq!(got.steps, []);
        assert_eq!(got.later, []);
    }
}

// The wait is recorded as the item's hold; other holds must not wait a day for its next try.
// AC: TU-05.4
#[test]
fn a_resting_item_keeps_its_own_hold_and_no_other() {
    let own = Place::Item {
        kind: ItemKind::Story,
        key: "S1".to_owned(),
    };
    let mut f = facts(vec![refining(vec![fault(); 3])]);
    f.holds = vec![
        hold(own.clone(), StepKind::Start, Some(900 + HOUR)),
        hold(Place::Host, StepKind::Start, Some(1001)),
    ];
    let got = decide(&f);
    assert_eq!(got.steps, []);
    assert_eq!(got.later.len(), 1);
    assert_eq!(got.over, [(Place::Host, StepKind::Start)]);
    // Its time has come: the start is the try of its own hold.
    f.now = 900 + HOUR;
    f.holds.pop();
    let got = decide(&f);
    assert_eq!(got.steps.len(), 1);
    assert_eq!(got.tried, [(own, StepKind::Start)]);
}

// Nobody knows when it ended: the item waits until that is recorded.
// AC: TU-05.4
#[test]
fn a_row_whose_last_end_is_not_recorded_still_waits() {
    let mut s = refining(vec![interrupted(); 3]);
    s.runs[2].ended_at = None;
    assert!(!starts(1000, &s));
    s.runs[2].ended_at = Some(1000);
    assert!(starts(1000 + HOUR, &s));
}

// The CLI named a reset that had passed when the run ended: it says nothing of when the limit ends,
// and the run would start again at once, each time.
// AC: TU-05.4
#[test]
fn a_reset_that_is_not_after_the_run_s_end_counts_as_unknown() {
    for passed in [900, 899, 0] {
        let s = refining(vec![limited(Some(passed)); 3]);
        assert!(!starts(1000, &s), "{passed}");
    }
    assert!(starts(1000, &refining(vec![limited(Some(901)); 3])));
}
