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
