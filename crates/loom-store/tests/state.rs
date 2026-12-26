//! Behaviour of the state store against a throwaway PostgreSQL.

use std::time::Duration;

use loom_core::run::RunId;
use loom_core::state::{
    Actor, Cause, EpicState, EpicStatus, ItemKind, ItemRef, ItemStatus, StoryState, StoryStatus,
    StoryWork,
};
use loom_store::StoreError;
use loom_store::state::{MoveRequest, StateStore, Target};
use loom_store::testing::TestDb;
use sqlx::postgres::PgListener;

const PROJECT: &str = "theos";

fn epic_ref(key: &str) -> ItemRef {
    ItemRef {
        project: PROJECT.into(),
        kind: ItemKind::Epic,
        key: key.into(),
        component: "core".into(),
        epic: None,
    }
}

fn story_ref(key: &str, epic: Option<&str>) -> ItemRef {
    ItemRef {
        project: PROJECT.into(),
        kind: ItemKind::Story,
        key: key.into(),
        component: "core".into(),
        epic: epic.map(str::to_owned),
    }
}

fn epic_move(key: &str, to: EpicState, idem: &str) -> MoveRequest {
    MoveRequest {
        item: epic_ref(key),
        to: Target::Epic(to),
        actor: Actor::Loom,
        cause: Cause::Scripted { note: "t".into() },
        idempotency_key: idem.into(),
    }
}

fn story_move(key: &str, epic: Option<&str>, to: StoryState, idem: &str) -> MoveRequest {
    MoveRequest {
        item: story_ref(key, epic),
        to: Target::Story(to),
        actor: Actor::Loom,
        cause: Cause::Scripted { note: "t".into() },
        idempotency_key: idem.into(),
    }
}

// AC: TU-02.2
#[tokio::test]
async fn first_move_then_flow() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    store
        .apply(&epic_move("ED-1", EpicState::Intake, "a"))
        .await
        .unwrap();
    store
        .apply(&epic_move("ED-1", EpicState::Active, "b"))
        .await
        .unwrap();
    let mut first = story_move("ED-2", Some("ED-1"), StoryState::Queued, "c");
    first.actor = Actor::Decider;
    first.cause = Cause::RunStarted { run: RunId::new() };
    store.apply(&first).await.unwrap();
    store
        .apply(&story_move("ED-2", Some("ED-1"), StoryState::Refining, "d"))
        .await
        .unwrap();
    let events = store
        .events(PROJECT, ItemKind::Story, "ED-2")
        .await
        .unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!((events[0].seq, events[1].seq), (1, 2));
    assert_eq!(events[0].from, None);
    assert_eq!(events[1].from, Some(ItemStatus::Story(StoryStatus::Queued)));
    assert_eq!(events[1].to, ItemStatus::Story(StoryStatus::Refining));
    assert_eq!(events[0].actor, Actor::Decider);
    assert_eq!(events[0].cause, first.cause);
    assert_eq!(events[0].item, story_ref("ED-2", Some("ED-1")));
    let age = time::OffsetDateTime::now_utc() - events[0].at;
    assert!(age.whole_seconds().abs() < 60, "{age}");
    let current = store
        .current(PROJECT, ItemKind::Epic, "ED-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.status, ItemStatus::Epic(EpicStatus::Active));
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn every_actor_and_cause_round_trips() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    let run = RunId::new();
    let moves = [
        (Actor::Loom, Cause::RunStarted { run }, StoryState::Queued),
        (
            Actor::Decider,
            Cause::PrOpened { pr: 7 },
            StoryState::Refining,
        ),
        (
            Actor::Jann,
            Cause::Blocked {
                run: None,
                note: "n".into(),
            },
            StoryState::Blocked,
        ),
    ];
    for (i, (actor, cause, to)) in moves.iter().enumerate() {
        let mut m = story_move("ED-5", None, *to, &format!("k{i}"));
        m.actor = *actor;
        m.cause = cause.clone();
        store.apply(&m).await.unwrap();
    }
    let events = store
        .events(PROJECT, ItemKind::Story, "ED-5")
        .await
        .unwrap();
    assert_eq!(events.len(), 3);
    for (event, (actor, cause, _)) in events.iter().zip(moves.iter()) {
        assert_eq!(&event.actor, actor);
        assert_eq!(&event.cause, cause);
    }
    db.drop_db().await.unwrap();
}

// AC: TU-02.1
// AC: TU-02.2
#[tokio::test]
async fn illegal_move_is_refused_and_stores_nothing() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    store
        .apply(&story_move("ED-2", None, StoryState::Queued, "a"))
        .await
        .unwrap();
    let err = store
        .apply(&story_move("ED-2", None, StoryState::Merged, "b"))
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Illegal(_)), "{err:?}");
    let events = store
        .events(PROJECT, ItemKind::Story, "ED-2")
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    db.drop_db().await.unwrap();
}

// AC: TU-02.1
// AC: TU-02.2
#[tokio::test]
async fn blocked_remembers_and_returns() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    for (i, to) in [
        StoryState::Queued,
        StoryState::Refining,
        StoryState::Refined,
        StoryState::Implementing,
        StoryState::Blocked,
    ]
    .into_iter()
    .enumerate()
    {
        store
            .apply(&story_move("ED-2", None, to, &format!("k{i}")))
            .await
            .unwrap();
    }
    let blocked = ItemStatus::Story(StoryStatus::Blocked {
        from: StoryWork::Implementing,
    });
    let current = store
        .current(PROJECT, ItemKind::Story, "ED-2")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.status, blocked);
    let err = store
        .apply(&story_move("ED-2", None, StoryState::Refined, "x"))
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Illegal(_)), "{err:?}");
    store
        .apply(&story_move("ED-2", None, StoryState::Implementing, "y"))
        .await
        .unwrap();
    let events = store
        .events(PROJECT, ItemKind::Story, "ED-2")
        .await
        .unwrap();
    assert_eq!(events.len(), 6);
    assert_eq!(events[4].to, blocked);
    assert_eq!(events[5].from, Some(blocked));
    assert_eq!(events[5].to, ItemStatus::Story(StoryStatus::Implementing));
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn kind_mismatch() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    let mut m = story_move("ED-2", None, StoryState::Queued, "a");
    m.to = Target::Epic(EpicState::Intake);
    let err = store.apply(&m).await.unwrap_err();
    assert!(matches!(err, StoreError::KindMismatch { .. }), "{err:?}");
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn same_key_same_move_returns_the_stored_event() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    let m = story_move("ED-2", None, StoryState::Queued, "same");
    let first = store.apply(&m).await.unwrap();
    let again = store.apply(&m).await.unwrap();
    assert_eq!(first.id, again.id);
    let events = store
        .events(PROJECT, ItemKind::Story, "ED-2")
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn same_key_other_move_is_a_mismatch() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    store
        .apply(&story_move("ED-2", None, StoryState::Queued, "same"))
        .await
        .unwrap();
    let err = store
        .apply(&story_move("ED-2", None, StoryState::Refining, "same"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, StoreError::IdempotencyMismatch { .. }),
        "{err:?}"
    );
    let events = store
        .events(PROJECT, ItemKind::Story, "ED-2")
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn racing_first_events_one_wins() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    let a = story_move("ED-2", None, StoryState::Queued, "a");
    let b = story_move("ED-2", None, StoryState::Queued, "b");
    let (ra, rb) = tokio::join!(store.apply(&a), store.apply(&b));
    let loser = match (ra, rb) {
        (Ok(_), Err(e)) | (Err(e), Ok(_)) => e,
        both => panic!("expected exactly one success: {both:?}"),
    };
    assert!(
        matches!(loser, StoreError::Conflict { .. } | StoreError::Illegal(_)),
        "{loser:?}"
    );
    let events = store
        .events(PROJECT, ItemKind::Story, "ED-2")
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn story_needs_its_epic() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    let err = store
        .apply(&story_move("ED-2", Some("ED-9"), StoryState::Queued, "a"))
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::UnknownEpic { .. }), "{err:?}");
    let mut other = epic_move("ED-9", EpicState::Intake, "b");
    other.item.component = "web".into();
    store.apply(&other).await.unwrap();
    let err = store
        .apply(&story_move("ED-2", Some("ED-9"), StoryState::Queued, "c"))
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::UnknownEpic { .. }), "{err:?}");
    store
        .apply(&story_move("ED-3", None, StoryState::Queued, "d"))
        .await
        .unwrap();
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn a_story_without_an_epic_rebuilds_and_verifies() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    for (n, to) in [
        StoryState::Queued,
        StoryState::Refining,
        StoryState::Refined,
        StoryState::Implementing,
        StoryState::InReview,
        StoryState::Merged,
    ]
    .into_iter()
    .enumerate()
    {
        let event = store
            .apply(&story_move("BL-1", None, to, &format!("bl-{n}")))
            .await
            .unwrap();
        assert_eq!(event.item.epic, None);
    }
    let current = store
        .current(PROJECT, ItemKind::Story, "BL-1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current.item.epic, None);
    let rebuilt = store
        .rebuild(PROJECT, ItemKind::Story, "BL-1")
        .await
        .unwrap();
    assert_eq!(rebuilt, Some(current.status));
    store.verify().await.unwrap();
    let snapshot = store.snapshot(PROJECT).await.unwrap();
    assert!(
        snapshot
            .iter()
            .any(|s| s.item.key == "BL-1" && s.item.epic.is_none())
    );
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn notify_on_commit_only() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    let mut listener = PgListener::connect_with(db.pool()).await.unwrap();
    listener.listen("loom_state").await.unwrap();
    store
        .apply(&story_move("ED-2", None, StoryState::Queued, "a"))
        .await
        .unwrap();
    let note = tokio::time::timeout(Duration::from_secs(5), listener.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.payload(), PROJECT);
    store
        .apply(&story_move("ED-2", None, StoryState::Merged, "b"))
        .await
        .unwrap_err();
    let quiet = tokio::time::timeout(Duration::from_millis(200), listener.recv()).await;
    assert!(quiet.is_err(), "a refused move notified");
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn identity_is_fixed_by_the_first_event() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    store
        .apply(&epic_move("ED-1", EpicState::Intake, "a"))
        .await
        .unwrap();
    store
        .apply(&story_move("ED-2", Some("ED-1"), StoryState::Queued, "b"))
        .await
        .unwrap();
    let mut other_component = story_move("ED-2", Some("ED-1"), StoryState::Refining, "c");
    other_component.item.component = "web".into();
    let err = store.apply(&other_component).await.unwrap_err();
    assert!(
        matches!(err, StoreError::IdentityMismatch { .. }),
        "{err:?}"
    );
    let other_epic = story_move("ED-2", None, StoryState::Refining, "d");
    let err = store.apply(&other_epic).await.unwrap_err();
    assert!(
        matches!(err, StoreError::IdentityMismatch { .. }),
        "{err:?}"
    );
    let events = store
        .events(PROJECT, ItemKind::Story, "ED-2")
        .await
        .unwrap();
    assert_eq!(events.len(), 1);
    db.drop_db().await.unwrap();
}

async fn run_mixed(store: &StateStore) -> Result<(), StoreError> {
    use StoryState::{Blocked, Implementing, InReview, Merged, Queued, Refined, Refining};
    let mut n = 0;
    let mut key = || {
        n += 1;
        format!("m{n}")
    };
    for to in [
        EpicState::Intake,
        EpicState::Active,
        EpicState::Blocked,
        EpicState::Active,
        EpicState::Done,
        EpicState::Intake,
        EpicState::Active,
    ] {
        store.apply(&epic_move("ED-1", to, &key())).await?;
    }
    let paths: [(&str, &[StoryState]); 3] = [
        (
            "ED-2",
            &[
                Queued,
                Refining,
                Refined,
                Implementing,
                Blocked,
                Implementing,
            ],
        ),
        ("ED-3", &[Queued, Refining, Queued, Refining]),
        (
            "ED-4",
            &[Queued, Refining, Refined, Implementing, InReview, Merged],
        ),
    ];
    for (story, path) in paths {
        for to in path {
            store
                .apply(&story_move(story, Some("ED-1"), *to, &key()))
                .await?;
        }
    }
    Ok(())
}

// AC: TU-02.2
#[tokio::test]
async fn rebuild_equals_current_after_a_mixed_run() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    run_mixed(&store).await.unwrap();
    for (kind, key) in [
        (ItemKind::Epic, "ED-1"),
        (ItemKind::Story, "ED-2"),
        (ItemKind::Story, "ED-3"),
        (ItemKind::Story, "ED-4"),
    ] {
        let current = store.current(PROJECT, kind, key).await.unwrap().unwrap();
        let rebuilt = store.rebuild(PROJECT, kind, key).await.unwrap();
        assert_eq!(rebuilt, Some(current.status), "{key}");
    }
    assert_eq!(
        store
            .rebuild(PROJECT, ItemKind::Story, "nope")
            .await
            .unwrap(),
        None
    );
    store.verify().await.unwrap();
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn verify_finds_a_tampered_row() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    run_mixed(&store).await.unwrap();
    sqlx::query("update current_state set state = 'refined' where key = 'ED-3'")
        .execute(db.pool())
        .await
        .unwrap();
    let err = store.verify().await.unwrap_err();
    assert!(
        matches!(&err, StoreError::Diverged { item, .. } if item.contains("ED-3")),
        "{err:?}"
    );
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn verify_finds_a_tampered_identity() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    run_mixed(&store).await.unwrap();
    sqlx::query("update current_state set epic_key = 'ED-9' where key = 'ED-2'")
        .execute(db.pool())
        .await
        .unwrap();
    let err = store.verify().await.unwrap_err();
    assert!(
        matches!(&err, StoreError::Diverged { item, detail }
            if item.contains("ED-2") && detail.contains("identity")),
        "{err:?}"
    );
    sqlx::query(
        "update current_state set epic_key = 'ED-1', component = 'other' where key = 'ED-2'",
    )
    .execute(db.pool())
    .await
    .unwrap();
    let err = store.verify().await.unwrap_err();
    assert!(matches!(&err, StoreError::Diverged { .. }), "{err:?}");
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn verify_finds_a_tampered_blocked_from() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    store
        .apply(&story_move("ED-7", None, StoryState::Queued, "b1"))
        .await
        .unwrap();
    store
        .apply(&story_move("ED-7", None, StoryState::Refining, "b2"))
        .await
        .unwrap();
    store
        .apply(&story_move("ED-7", None, StoryState::Blocked, "b3"))
        .await
        .unwrap();
    store.verify().await.unwrap();
    sqlx::query("update current_state set blocked_from = 'queued' where key = 'ED-7'")
        .execute(db.pool())
        .await
        .unwrap();
    let err = store.verify().await.unwrap_err();
    assert!(
        matches!(&err, StoreError::Diverged { item, .. } if item.contains("ED-7")),
        "{err:?}"
    );
    sqlx::query(
        "update current_state set blocked_from = 'refining', state = 'queued' where key = 'ED-7'",
    )
    .execute(db.pool())
    .await
    .unwrap();
    let err = store.verify().await.unwrap_err();
    assert!(
        matches!(
            &err,
            StoreError::Diverged { .. } | StoreError::Corrupt { .. }
        ),
        "{err:?}"
    );
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn verify_finds_a_last_event_that_disagrees_on_blocked_from() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    for (to, cause) in [
        (StoryState::Queued, "c1"),
        (StoryState::Refining, "c2"),
        (StoryState::Blocked, "c3"),
    ] {
        store
            .apply(&story_move("ED-8", None, to, cause))
            .await
            .unwrap();
    }
    store.verify().await.unwrap();
    // Only the last event changes, to another valid origin: the row still equals the fold, so
    // the status comparison passes and only the blocked-from check can notice.
    let tampered = sqlx::query(
        "update state_events set blocked_from = 'queued'          where key = 'ED-8' and seq = 3 and blocked_from = 'refining'",
    )
    .execute(db.pool())
    .await
    .unwrap();
    assert_eq!(tampered.rows_affected(), 1);
    let err = store.verify().await.unwrap_err();
    assert!(
        matches!(&err, StoreError::Diverged { item, detail }
            if item.contains("ED-8") && detail.contains("blocked from")),
        "{err:?}"
    );
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn corrupt_state_name() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    run_mixed(&store).await.unwrap();
    sqlx::query("update current_state set state = 'archived' where key = 'ED-3'")
        .execute(db.pool())
        .await
        .unwrap();
    let check = |err: StoreError| {
        assert!(
            matches!(&err, StoreError::Corrupt { item, detail }
                if item.contains("ED-3") && detail.contains("archived")),
            "{err:?}"
        );
    };
    check(
        store
            .current(PROJECT, ItemKind::Story, "ED-3")
            .await
            .unwrap_err(),
    );
    check(store.verify().await.unwrap_err());
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn snapshot_is_per_project() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    for project in ["a", "b"] {
        for (key, to) in [("S-2", StoryState::Queued), ("S-1", StoryState::Queued)] {
            let mut request = story_move(key, None, to, &format!("{project}-{key}"));
            request.item.project = project.into();
            store.apply(&request).await.unwrap();
        }
    }
    let mut epic = epic_move("E-1", EpicState::Intake, "ae");
    epic.item.project = "a".into();
    store.apply(&epic).await.unwrap();
    let snapshot = store.snapshot("a").await.unwrap();
    assert!(snapshot.iter().all(|s| s.item.project == "a"));
    let keys: Vec<_> = snapshot.iter().map(|s| s.item.key.as_str()).collect();
    assert_eq!(keys, ["E-1", "S-1", "S-2"]);
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn listener_reports_reconnect() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    let mut listener = store.listener().await.unwrap();
    let mut request = story_move("S-1", None, StoryState::Queued, "one");
    request.item.project = "a".into();
    store.apply(&request).await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), listener.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first.as_deref(), Some("a"));

    let killed: (i64,) = sqlx::query_as(
        "select count(pg_terminate_backend(pid)) from pg_stat_activity \
         where datname = current_database() and pid <> pg_backend_pid() \
         and query ilike 'listen%'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(killed.0, 1);
    let lost = tokio::time::timeout(Duration::from_secs(10), listener.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lost, None);

    let mut again = story_move("S-2", None, StoryState::Queued, "two");
    again.item.project = "a".into();
    store.apply(&again).await.unwrap();
    let next = tokio::time::timeout(Duration::from_secs(5), listener.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.as_deref(), Some("a"));
    // The pool waits for the listener's connection when it closes.
    drop(listener);
    db.drop_db().await.unwrap();
}

const INSERT_EVENT: &str = "insert into state_events (project, kind, key, seq, component, \
    to_state, actor, cause, idempotency_key) \
    values ('theos', 'story', $1, 1, 'core', 'queued', 'loom', '{}'::jsonb, $2)";

// AC: TU-02.2
#[tokio::test]
async fn a_taken_seq_is_a_conflict() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    // An event 1 of the item without a current state: the next first move collides with it.
    sqlx::query(INSERT_EVENT)
        .bind("ED-2")
        .bind("other")
        .execute(db.pool())
        .await
        .unwrap();
    let err = store
        .apply(&story_move("ED-2", None, StoryState::Queued, "mine"))
        .await
        .unwrap_err();
    assert!(
        matches!(&err, StoreError::Conflict { key } if key == "ED-2"),
        "{err:?}"
    );
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn a_racing_idempotency_key_is_a_conflict() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    // Another transaction holds the key uncommitted, so `apply` does not see it and waits at the
    // insert until the key is committed.
    let mut holder = db.pool().begin().await.unwrap();
    sqlx::query(INSERT_EVENT)
        .bind("ED-9")
        .bind("shared")
        .execute(&mut *holder)
        .await
        .unwrap();
    let request = story_move("ED-2", None, StoryState::Queued, "shared");
    let task = tokio::spawn({
        let store = store.clone();
        async move { store.apply(&request).await }
    });
    for _ in 0..400 {
        let waiting: (i64,) = sqlx::query_as(
            "select count(*) from pg_stat_activity \
             where datname = current_database() and wait_event_type = 'Lock'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        if waiting.0 == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    holder.commit().await.unwrap();
    let err = task.await.unwrap().unwrap_err();
    assert!(
        matches!(&err, StoreError::Conflict { key } if key == "shared"),
        "{err:?}"
    );
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn verify_finds_events_that_break_the_rules() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    run_mixed(&store).await.unwrap();
    // ED-4 would start in `merged`, which no first move may reach.
    sqlx::query("update state_events set to_state = 'merged' where key = 'ED-4' and seq = 1")
        .execute(db.pool())
        .await
        .unwrap();
    let err = store.verify().await.unwrap_err();
    assert!(
        matches!(&err, StoreError::Diverged { item, detail }
            if item.contains("ED-4") && detail.contains("break the rules")),
        "{err:?}"
    );
    let rebuilt = store.rebuild(PROJECT, ItemKind::Story, "ED-4").await;
    assert!(
        matches!(rebuilt, Err(StoreError::Illegal(_))),
        "{rebuilt:?}"
    );
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn verify_finds_a_wrong_seq() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    run_mixed(&store).await.unwrap();
    sqlx::query("update current_state set seq = seq + 1 where key = 'ED-3'")
        .execute(db.pool())
        .await
        .unwrap();
    let err = store.verify().await.unwrap_err();
    assert!(
        matches!(&err, StoreError::Diverged { item, detail }
            if item.contains("ED-3") && detail.contains("seq")),
        "{err:?}"
    );
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn verify_finds_a_missing_current_state() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    run_mixed(&store).await.unwrap();
    sqlx::query("delete from current_state where key = 'ED-3'")
        .execute(db.pool())
        .await
        .unwrap();
    let err = store.verify().await.unwrap_err();
    assert!(
        matches!(&err, StoreError::Diverged { item, detail }
            if item.contains("ED-3") && detail.contains("current None")),
        "{err:?}"
    );
    db.drop_db().await.unwrap();
}

// AC: TU-02.2
#[tokio::test]
async fn other_insert_errors_are_database_errors() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    // A unique violation of a constraint `apply` does not know, and a plain failure.
    for (code, constraint) in [("23505", "some_other_key"), ("P0001", "")] {
        sqlx::query(&format!(
            "create or replace function refuse() returns trigger language plpgsql as $$              begin raise exception 'refused' using errcode = '{code}', constraint = '{constraint}';              end $$"
        ))
        .execute(db.pool())
        .await
        .unwrap();
        sqlx::query("drop trigger if exists refuse on state_events")
            .execute(db.pool())
            .await
            .unwrap();
        sqlx::query(
            "create trigger refuse before insert on state_events              for each row execute function refuse()",
        )
        .execute(db.pool())
        .await
        .unwrap();
        let err = store
            .apply(&story_move("ED-2", None, StoryState::Queued, "one"))
            .await
            .unwrap_err();
        assert!(matches!(err, StoreError::Database(_)), "{err:?}");
    }
    assert!(
        store
            .current(PROJECT, ItemKind::Story, "ED-2")
            .await
            .unwrap()
            .is_none()
    );
    db.drop_db().await.unwrap();
}

/// Waits until some backend of the test database waits on a lock; `false` after five seconds.
async fn wait_for_lock_waiter(db: &TestDb) -> Result<bool, sqlx::Error> {
    for _ in 0..500 {
        let waiting: i64 = sqlx::query_scalar(
            "select count(*) from pg_stat_activity              where datname = current_database() and wait_event_type = 'Lock'",
        )
        .fetch_one(db.pool())
        .await?;
        if waiting > 0 {
            return Ok(true);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    Ok(false)
}

// AC: TU-02.2
#[tokio::test]
async fn a_key_that_raced_on_an_existing_item_returns_the_stored_event() {
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    store
        .apply(&epic_move("ED-1", EpicState::Intake, "first"))
        .await
        .unwrap();

    // The "winner": holds the item's row lock, stores the move under the key, commits later.
    let mut holder = db.pool().begin().await.unwrap();
    sqlx::query("select 1 from current_state where key = 'ED-1' for update")
        .execute(&mut *holder)
        .await
        .unwrap();

    let request = epic_move("ED-1", EpicState::Active, "raced");
    let loser = tokio::spawn({
        let store = store.clone();
        let request = request.clone();
        async move { store.apply(&request).await }
    });
    assert!(
        wait_for_lock_waiter(&db).await.unwrap(),
        "no backend waited on a lock"
    );

    sqlx::query(
        "insert into state_events (project, kind, key, seq, component, epic_key, from_state, \
         to_state, actor, cause, idempotency_key) \
         values ($1, 'epic', 'ED-1', 2, 'core', null, 'intake', 'active', 'loom', $2, 'raced')",
    )
    .bind(PROJECT)
    .bind(sqlx::types::Json(&request.cause))
    .execute(&mut *holder)
    .await
    .unwrap();
    sqlx::query("update current_state set state = 'active', seq = 2 where key = 'ED-1'")
        .execute(&mut *holder)
        .await
        .unwrap();
    holder.commit().await.unwrap();

    let event = loser.await.unwrap().unwrap();
    assert_eq!((event.seq, event.idempotency_key.as_str()), (2, "raced"));
    assert_eq!(
        store
            .events(PROJECT, ItemKind::Epic, "ED-1")
            .await
            .unwrap()
            .len(),
        2
    );
    db.drop_db().await.unwrap();
}
