//! Several places that are broken at once (spec P05 §11.3). A step that fails at one of them ends the
//! other holds it tried, so a place may be found broken anew. The gaps grow all the same: nothing tries
//! every minute for hours.

use super::{With, facts, hold, story};
use crate::fault::Place;
use crate::reconcile::holds::{Hold, StepKind, gap, needs};
use crate::reconcile::{Facts, ItemFacts, Step, decide};
use crate::state::{ItemKind, StoryStatus};

/// The poll interval, and the time between two passes.
const POLL: i64 = 60;
/// How many passes three hours have.
const PASSES: usize = 180;

/// Where the start of a story always fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum At {
    Host,
    ItsRepository,
    Itself,
}

/// A queued story that works in `repo` and whose start fails `at` a place.
fn broken(key: &str, repo: &str, at: At) -> (ItemFacts, Place) {
    let item = story(key, "E").story_at(StoryStatus::Queued).with(|i| {
        i.item.component = format!("c-{repo}");
        i.repository = Ok(repo.to_owned());
    });
    let place = match at {
        At::Host => Place::Host,
        At::ItsRepository => Place::Repository {
            repo: repo.to_owned(),
        },
        At::Itself => Place::Item {
            kind: ItemKind::Story,
            key: key.to_owned(),
        },
    };
    (item, place)
}

/// The next try after `tries` failures, the last one at `now`.
fn after_gap(tries: u32, now: i64) -> i64 {
    now + i64::try_from(gap(tries, 60)).unwrap()
}

/// The reconciler's loop over `stories`; how many of their starts failed in three hours.
fn failures(stories: &[(ItemFacts, Place)]) -> usize {
    let items = stories.iter().map(|(item, _)| item.clone()).collect();
    let mut f = Facts {
        max_runs: 10,
        ..facts(items)
    };
    let mut failed = 0;
    for _ in 0..PASSES {
        let decision = decide(&f);
        let tried = |hold: &Hold| (decision.tried).contains(&(hold.place.clone(), StepKind::Start));
        for hold in f.holds.iter_mut().filter(|h| tried(h)) {
            hold.next_try = Some(after_gap(hold.tries, f.now));
        }
        for step in &decision.steps {
            let Step::StartRun { item, .. } = step else {
                panic!("{step:?}");
            };
            let (of, at) = stories.iter().find(|(s, _)| s.item == *item).unwrap();
            let needed = needs(step, of, &f.places);
            let carried = |h: &Hold| needed.contains(&h.place) && tried(h);
            fail(&mut f.holds, at, f.now, carried);
            failed += 1;
        }
        f.now += POLL;
    }
    failed
}

/// What the reconciler writes when a step that `carried` some holds fails `at` a place.
fn fail(holds: &mut Vec<Hold>, at: &Place, now: i64, carried: impl Fn(&Hold) -> bool) {
    holds.retain(|h| h.place == *at || !carried(h));
    match holds.iter_mut().find(|h| h.place == *at) {
        Some(hold) if carried(hold) => {
            hold.tries += 1;
            hold.next_try = Some(after_gap(hold.tries, now));
        }
        Some(hold) => hold.next_try = hold.next_try.max(Some(after_gap(1, now))),
        None => holds.push(hold(at.clone(), StepKind::Start, Some(after_gap(1, now)))),
    }
}

// Three stories in one or two repositories; each one's start fails at the host, at its repository or for
// itself, in every combination.
// AC: TU-05.4
#[test]
fn places_that_are_broken_together_do_not_make_each_other_s_gaps_start_anew() {
    // One broken place alone: after 0, 1, 3, 7 and 15 minutes, then every 15.
    let alone = failures(&[broken("S1", "o/a", At::Host)]);
    assert_eq!(alone, 15);
    // Together they are tried as often as if each were the only one.
    let each = [At::Host, At::ItsRepository, At::Itself].map(|at| [("o/a", at), ("o/b", at)]);
    let each = each.concat();
    for first in &each {
        for second in &each {
            for third in &each {
                let of = |key, (repo, at): &(&str, At)| broken(key, repo, *at);
                let all = [of("S1", first), of("S2", second), of("S3", third)];
                let got = failures(&all);
                assert!(got <= 3 * alone, "{got}: {first:?} {second:?} {third:?}");
            }
        }
    }
}
