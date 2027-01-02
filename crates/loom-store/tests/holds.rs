//! Behaviour of the holds and the server's last pass against a throwaway PostgreSQL.

use std::time::Duration;

use loom_core::fault::{Fault, Place};
use loom_core::reconcile::holds::{Hold, StepKind, gap};
use loom_core::state::ItemKind;
use loom_store::holds::{HoldStore, NextTry};
use loom_store::server_status::ServerStatusStore;
use loom_store::testing::TestDb;

const POLL: u64 = 60;

fn store(db: &TestDb) -> HoldStore {
    HoldStore::new(db.pool().clone(), Duration::from_secs(POLL))
}

fn repo(slug: &str) -> Place {
    Place::Repository { repo: slug.into() }
}

fn item(key: &str) -> Place {
    Place::Item {
        kind: ItemKind::Story,
        key: key.into(),
    }
}

fn fault(place: &Place, what: &str) -> Fault {
    Fault::new(place.clone(), what)
}

/// The only hold there is.
async fn only(holds: &HoldStore) -> Hold {
    let mut all = holds.current().await.unwrap_or_default();
    assert_eq!(all.len(), 1, "{all:?}");
    all.remove(0)
}

fn secs(n: u64) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

// AC: TU-05.4
#[tokio::test]
async fn a_second_fail_keeps_since_raises_tries_and_moves_the_next_try_by_the_gap() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    let place = repo("FPGSchiba/theos-editor");
    let first = holds
        .fail(
            &fault(&place, "fetch failed"),
            StepKind::Poll,
            NextTry::Gap,
            1_000,
        )
        .await
        .unwrap();
    assert_eq!(
        first,
        Hold {
            id: first.id,
            failures: 1,
            place: place.clone(),
            kind: StepKind::Poll,
            what: "fetch failed".into(),
            since: 1_000,
            tries: 1,
            next_try: Some(1_000 + secs(gap(1, POLL))),
            holds_back: vec![],
        }
    );
    let second = holds
        .fail(
            &fault(&place, "not found"),
            StepKind::Poll,
            NextTry::Gap,
            1_100,
        )
        .await
        .unwrap();
    assert_eq!(second.since, 1_000);
    assert_eq!(second.tries, 2);
    assert_eq!(second.what, "not found");
    assert_eq!(second.next_try, Some(1_100 + secs(gap(2, POLL))));
    assert_eq!(holds.current().await.unwrap(), vec![second]);
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn simultaneous_fails_make_one_hold_and_lose_no_try() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    let racers: Vec<_> = (0..8)
        .map(|_| {
            let holds = holds.clone();
            tokio::spawn(async move {
                holds
                    .fail(
                        &Fault::new(Place::Host, "podman is away"),
                        StepKind::Start,
                        NextTry::Gap,
                        500,
                    )
                    .await
                    .map(|_| ())
            })
        })
        .collect();
    for racer in racers {
        racer.await.unwrap().unwrap();
    }
    let current = holds.current().await.unwrap();
    assert_eq!(current.len(), 1);
    assert_eq!(current[0].tries, 8);
    assert_eq!(current[0].since, 500);
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn an_ended_hold_stays_as_history_and_the_next_fail_starts_a_new_one() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    let place = Place::Decider;
    for _ in 0..3 {
        holds
            .fail(&fault(&place, "away"), StepKind::Intake, NextTry::Gap, 10)
            .await
            .unwrap();
    }
    let hold = only(&holds).await;
    assert!(holds.end(&hold).await.unwrap());
    assert_eq!(holds.current().await.unwrap().len(), 0);
    let count = || async {
        let (total,): (i64,) = sqlx::query_as("select count(*) from holds")
            .fetch_one(db.pool())
            .await
            .unwrap();
        total
    };
    assert_eq!(count().await, 1, "the ended hold is kept");
    let again = holds
        .fail(
            &fault(&place, "away again"),
            StepKind::Intake,
            NextTry::Gap,
            900,
        )
        .await
        .unwrap();
    assert_eq!((again.tries, again.since), (1, 900));
    assert_eq!(count().await, 2);
    // What has ended has nothing to end, and the hold that began since is another one.
    assert_ne!(again.id, hold.id);
    assert!(!holds.end(&hold).await.unwrap());
    assert!(!holds.tried(&hold, 9_000).await.unwrap());
    assert_eq!(only(&holds).await, again);
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn two_kinds_on_one_place_are_two_holds_and_end_one_at_a_time() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    let place = repo("o/n");
    for kind in [StepKind::Poll, StepKind::Finish] {
        holds
            .fail(&fault(&place, "x"), kind, NextTry::Gap, 10)
            .await
            .unwrap();
    }
    let current = holds.current().await.unwrap();
    assert_eq!(current.len(), 2);
    assert_eq!(current[0].kind, StepKind::Poll);
    assert!(holds.end(&current[0]).await.unwrap());
    let left = holds.current().await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].kind, StepKind::Finish);
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn a_hold_tells_the_items_it_holds_back_and_tried_moves_the_next_try_on() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    let place = Place::Host;
    holds
        .fail(
            &fault(&place, "no image"),
            StepKind::Start,
            NextTry::Gap,
            100,
        )
        .await
        .unwrap();
    holds
        .holds_back(
            &place,
            StepKind::Start,
            &["ED-1".to_owned(), "ED-2".to_owned()],
        )
        .await
        .unwrap();
    let read = only(&holds).await;
    assert!(holds.tried(&read, 777).await.unwrap());
    let hold = only(&holds).await;
    assert_eq!(hold.failures, read.failures);
    assert_eq!(hold.holds_back, ["ED-1", "ED-2"]);
    assert_eq!(hold.next_try, Some(777));
    assert_eq!(hold.tries, 1, "a try is not a failure");
    // The list survives the next failure; the next try is the gap's.
    let hold = holds
        .fail(
            &fault(&place, "no image"),
            StepKind::Start,
            NextTry::Gap,
            800,
        )
        .await
        .unwrap();
    assert_eq!(hold.holds_back, ["ED-1", "ED-2"]);
    assert_eq!(hold.next_try, Some(800 + secs(gap(2, POLL))));
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn a_known_reset_and_a_restart_are_told_by_the_next_try() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    let at = holds
        .fail(
            &fault(&Place::Claude, "limit"),
            StepKind::Start,
            NextTry::At(9_000),
            100,
        )
        .await
        .unwrap();
    assert_eq!(at.next_try, Some(9_000));
    let restart = holds
        .fail(
            &fault(&Place::Host, "no price"),
            StepKind::Start,
            NextTry::Restart,
            100,
        )
        .await
        .unwrap();
    assert_eq!(restart.next_try, None);
    // A gap never shortens the reset. Once that has passed and was tried, the gaps go on from there.
    let limit = fault(&Place::Claude, "no reset told");
    let again = async |now| {
        let again = holds.fail(&limit, StepKind::Start, NextTry::Gap, now).await;
        again.unwrap()
    };
    let earlier = again(200).await;
    assert_eq!((earlier.tries, earlier.next_try), (2, Some(9_000)));
    assert_eq!(earlier.what, "limit");
    assert!(holds.tried(&earlier, 9_120).await.unwrap());
    let later = again(9_050).await;
    assert_eq!(
        (later.tries, later.next_try, later.what.as_str()),
        (3, Some(9_050 + secs(gap(3, POLL))), "no reset told")
    );
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn any_repository_between_sees_a_hold_that_began_before_and_ended_inside_the_span() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    let place = repo("o/n");
    assert!(!holds.any_repository_between(0, i64::MAX).await.unwrap());
    let began = holds.now().await.unwrap() - 100;
    holds
        .fail(&fault(&place, "away"), StepKind::Poll, NextTry::Gap, began)
        .await
        .unwrap();
    // Open: it holds during the whole span after it began.
    assert!(
        holds
            .any_repository_between(began + 10, began + 20)
            .await
            .unwrap()
    );
    assert!(!holds.any_repository_between(0, began - 1).await.unwrap());
    assert!(holds.end(&only(&holds).await).await.unwrap());
    let ended = holds.now().await.unwrap();
    // Began before the span, ended inside it.
    assert!(
        holds
            .any_repository_between(began + 50, ended + 50)
            .await
            .unwrap()
    );
    // Ended before the span.
    assert!(
        !holds
            .any_repository_between(ended + 10, ended + 20)
            .await
            .unwrap()
    );
    // Began after the span.
    assert!(!holds.any_repository_between(0, began - 1).await.unwrap());
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn only_a_repository_hold_counts_as_one_of_a_repository() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    for place in [Place::Host, Place::Claude, Place::Decider, item("ED-1")] {
        holds
            .fail(&fault(&place, "x"), StepKind::Start, NextTry::Gap, 100)
            .await
            .unwrap();
    }
    assert!(!holds.any_repository_between(0, i64::MAX).await.unwrap());
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn after_a_restart_every_hold_is_due_except_an_item_s_and_a_known_reset() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    let now = 5_000;
    let far = now + 10_000;
    let cases = [
        (repo("o/n"), StepKind::Poll, NextTry::Gap, 4_990),
        (Place::Host, StepKind::Start, NextTry::Restart, 100),
        (Place::Decider, StepKind::Intake, NextTry::Gap, 4_990),
        (item("ED-1"), StepKind::Finish, NextTry::At(far), 100),
        (item("ED-2"), StepKind::Start, NextTry::Restart, 100),
        (item("ED-3"), StepKind::Start, NextTry::Gap, 4_990),
        (Place::Claude, StepKind::Start, NextTry::At(far), 100),
    ];
    for (place, kind, next, at) in cases {
        holds
            .fail(&fault(&place, "x"), kind, next, at)
            .await
            .unwrap();
    }
    holds.after_restart(now).await.unwrap();
    let mut got: Vec<_> = holds
        .current()
        .await
        .unwrap()
        .into_iter()
        .map(|hold| (hold.place.to_string(), hold.next_try))
        .collect();
    got.sort();
    let gapped = Some(4_990 + secs(gap(1, POLL)));
    assert_eq!(
        got,
        [
            ("claude".to_owned(), Some(far)),
            ("decider".to_owned(), Some(now)),
            ("host".to_owned(), Some(now)),
            ("item story ED-1".to_owned(), Some(far)),
            ("item story ED-2".to_owned(), None),
            ("item story ED-3".to_owned(), gapped),
            ("repository o/n".to_owned(), Some(now)),
        ]
    );
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn a_try_clears_the_known_reset_so_a_restart_treats_it_as_a_gap() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    let place = Place::Claude;
    holds
        .fail(
            &fault(&place, "limit"),
            StepKind::Start,
            NextTry::At(9_000),
            100,
        )
        .await
        .unwrap();
    assert!(holds.tried(&only(&holds).await, 9_500).await.unwrap());
    holds.after_restart(200).await.unwrap();
    let [hold] = holds.current().await.unwrap().try_into().unwrap();
    assert_eq!(hold.next_try, Some(200));
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn the_database_clock_is_in_unix_seconds() {
    let db = TestDb::create().await.unwrap();
    let now = store(&db).now().await.unwrap();
    let host = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert!(now.abs_diff(secs(host)) < 60, "{now} against {host}");
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn the_server_s_last_pass_is_recorded_per_project() {
    let db = TestDb::create().await.unwrap();
    let status = ServerStatusStore::new(db.pool().clone());
    assert_eq!(status.get("theos").await.unwrap(), None);
    status.started("theos").await.unwrap();
    let started = status.get("theos").await.unwrap().unwrap();
    assert_eq!((started.slots, started.running), (0, 0));
    assert_eq!(started.last_pass_at, started.started_at);
    sqlx::query("update server_status set started_at = started_at - 1000, last_pass_at = last_pass_at - 1000")
        .execute(db.pool())
        .await
        .unwrap();
    status.passed("theos", 2, 1).await.unwrap();
    let pass = status.get("theos").await.unwrap().unwrap();
    assert_eq!((pass.slots, pass.running), (2, 1));
    assert!(
        pass.last_pass_at >= started.started_at,
        "the pass is of now"
    );
    assert_eq!(
        pass.started_at,
        started.started_at - 1000,
        "a pass keeps the start"
    );
    // A first pass without a start is recorded too; other projects are apart.
    status.passed("other", 1, 0).await.unwrap();
    let other = status.get("other").await.unwrap().unwrap();
    assert_eq!(other.started_at, other.last_pass_at);
    assert_eq!(status.get("theos").await.unwrap().unwrap(), pass);
    db.drop_db().await.unwrap();
}

// An item's rest is the same one on every pass, and what its start fails with shares its hold: whoever
// waits longer says why.
// AC: TU-05.4
#[tokio::test]
async fn the_later_next_try_of_a_hold_wins_and_the_same_one_again_changes_nothing() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    let only = async || only(&holds).await;
    let wait = async |what: &str, next, now| {
        let fault = fault(&item("ED-1"), what);
        holds
            .hold(&fault, StepKind::Start, next, now)
            .await
            .unwrap();
    };
    for now in [100, 160] {
        wait("rests", NextTry::At(3_700), now).await;
        let hold = only().await;
        assert_eq!(
            (hold.what.as_str(), hold.since, hold.tries, hold.next_try),
            ("rests", 100, 1, Some(3_700))
        );
    }
    // A gap that is over before, and one that is not.
    wait("no brief", NextTry::Gap, 200).await;
    assert_eq!(only().await.what, "rests");
    wait("no brief", NextTry::Gap, 3_690).await;
    let hold = only().await;
    assert_eq!(
        (hold.what.as_str(), hold.tries, hold.next_try),
        ("no brief", 1, Some(3_690 + secs(POLL)))
    );
    // Nothing is later than a restart.
    wait("no price", NextTry::Restart, 3_700).await;
    wait("rests", NextTry::At(i64::MAX), 3_700).await;
    let hold = only().await;
    assert_eq!((hold.what.as_str(), hold.next_try), ("no price", None));
    wait("no sign-in", NextTry::Restart, 3_800).await;
    assert_eq!(only().await.what, "no price");
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn a_known_reset_outlasts_a_restart_also_when_another_run_met_the_limit_first() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    for (what, next) in [("limit", NextTry::Gap), ("reset", NextTry::At(9_000))] {
        let fault = fault(&Place::Claude, what);
        holds
            .hold(&fault, StepKind::Start, next, 100)
            .await
            .unwrap();
    }
    holds.after_restart(200).await.unwrap();
    let next: Vec<_> = holds
        .current()
        .await
        .unwrap()
        .into_iter()
        .map(|h| h.next_try)
        .collect();
    assert_eq!(next, [Some(9_000)]);
    db.drop_db().await.unwrap();
}

// Whoever read a hold before somebody failed at its place knows an old one: it neither tries nor ends it. Two
// tries that overlap know the same one, so the first that gets past the place ends it.
// AC: TU-05.4
#[tokio::test]
async fn only_who_knows_the_last_failure_of_a_hold_tries_or_ends_it() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    let (host, start) = (fault(&Place::Host, "no image"), StepKind::Start);
    holds.fail(&host, start, NextTry::Gap, 100).await.unwrap();
    let read = only(&holds).await;
    assert!(holds.tried(&read, 1_000).await.unwrap());

    // Neither a try nor one that waits long: it is a failure.
    let met = holds.hold(&host, start, NextTry::Gap, 200).await.unwrap();
    assert_eq!((met.tries, met.next_try), (1, Some(1_000)));
    assert!(!holds.tried(&read, 7_000).await.unwrap());
    assert!(!holds.end(&read).await.unwrap());
    assert_eq!(only(&holds).await, met);

    for next_try in [2_000, 3_000] {
        assert!(holds.tried(&met, next_try).await.unwrap());
    }
    assert!(holds.end(&met).await.unwrap());
    assert_eq!(holds.current().await.unwrap(), vec![]);
    db.drop_db().await.unwrap();
}

// What the gap adds to a known reset is no less known: a restart before it makes nothing due. What waits for
// a restart is due then, whatever was known before.
// AC: TU-05.4
#[tokio::test]
async fn a_reset_stays_known_under_a_longer_gap_and_not_under_a_restart() {
    for (after, due) in [
        (NextTry::Gap, 9_050),
        (NextTry::At(50), 9_000),
        (NextTry::Restart, 300),
    ] {
        let db = TestDb::create().await.unwrap();
        let holds = store(&db);
        let (limit, start) = (fault(&Place::Claude, "limit"), StepKind::Start);
        for (next, now) in [(NextTry::At(9_000), 100), (after, 8_990)] {
            holds.hold(&limit, start, next, now).await.unwrap();
        }
        holds.after_restart(300).await.unwrap();
        assert_eq!(only(&holds).await.next_try, Some(due), "{after:?}");
        db.drop_db().await.unwrap();
    }
}

// An item's rest is no failure: telling it again changes nothing that a try has read.
// AC: TU-05.4
#[tokio::test]
async fn a_rest_waits_for_the_later_time_and_is_no_failure() {
    let db = TestDb::create().await.unwrap();
    let holds = store(&db);
    let rests = fault(&item("ED-1"), "rests");
    let start = StepKind::Start;
    for until in [3_700, 3_700, 3_000] {
        holds.rest(&rests, start, until, 100).await.unwrap();
        let hold = only(&holds).await;
        assert_eq!((hold.tries, hold.failures), (1, 0));
        assert_eq!(hold.next_try, Some(3_700));
    }
    let failed = fault(&item("ED-1"), "no brief");
    let hold = holds.fail(&failed, start, NextTry::Gap, 3_650).await;
    let hold = hold.unwrap();
    assert_eq!((hold.tries, hold.failures), (2, 1));
    assert_eq!(hold.next_try, Some(3_650 + secs(gap(2, POLL))));
    holds.rest(&rests, start, 9_000, 3_700).await.unwrap();
    let hold = only(&holds).await;
    assert_eq!((hold.what.as_str(), hold.next_try), ("rests", Some(9_000)));
    // Nothing is later than a restart.
    holds
        .fail(&failed, start, NextTry::Restart, 9_000)
        .await
        .unwrap();
    holds.rest(&rests, start, i64::MAX, 9_100).await.unwrap();
    assert_eq!(only(&holds).await.next_try, None);
    db.drop_db().await.unwrap();
}
