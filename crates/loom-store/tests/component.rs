//! Behaviour of the component store against a throwaway PostgreSQL.

use std::collections::BTreeSet;
use std::time::Duration;

use loom_core::component::{ComponentRef, ComponentStatus, PauseCause, PauseKind, StoryKind};
use loom_core::state::Actor;
use loom_store::StoreError;
use loom_store::component::{
    ComponentStore, NewComplianceStory, PauseChange, PauseRequest, StoryClose,
};
use loom_store::state::StateStore;
use loom_store::testing::TestDb;

const PROJECT: &str = "theos";

fn comp(name: &str) -> ComponentRef {
    ComponentRef {
        project: PROJECT.into(),
        component: name.into(),
    }
}

fn drift(rules: &[&str]) -> PauseCause {
    PauseCause::Drift {
        rules: rules.iter().map(ToString::to_string).collect(),
    }
}

fn request(name: &str, change: PauseChange, key: &str) -> PauseRequest {
    PauseRequest {
        component: comp(name),
        change,
        actor: Actor::Loom,
        idempotency_key: key.into(),
    }
}

fn story(name: &str, kind: StoryKind, key: &str) -> NewComplianceStory {
    NewComplianceStory {
        component: comp(name),
        kind,
        key: key.into(),
        rules: BTreeSet::from(["R1".to_owned()]),
        text: "body".into(),
    }
}

// AC: TU-06.4
#[tokio::test]
async fn pause_then_clear_is_active_again() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    let c = comp("core");
    assert_eq!(store.status(&c).await.unwrap(), ComponentStatus::Active);
    let s = store
        .change(&request("core", PauseChange::Pause(PauseCause::Jann), "a"))
        .await
        .unwrap();
    assert_eq!(s, ComponentStatus::Active.with(PauseCause::Jann));
    assert_eq!(store.status(&c).await.unwrap(), s);
    let s = store
        .change(&request("core", PauseChange::Clear(PauseKind::Jann), "b"))
        .await
        .unwrap();
    assert_eq!(s, ComponentStatus::Active);
    assert_eq!(store.status(&c).await.unwrap(), ComponentStatus::Active);
    let snap = store.snapshot(PROJECT).await.unwrap();
    assert_eq!(snap.len(), 1);
    assert_eq!(snap[0].component, c);
    store.verify(PROJECT).await.unwrap();
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn drift_with_other_rules_replaces_not_stacks() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    store
        .change(&request("core", PauseChange::Pause(drift(&["R3"])), "a"))
        .await
        .unwrap();
    let s = store
        .change(&request("core", PauseChange::Pause(drift(&["R2"])), "b"))
        .await
        .unwrap();
    assert_eq!(
        s,
        ComponentStatus::Paused {
            causes: vec![drift(&["R2"])]
        }
    );
    store.verify(PROJECT).await.unwrap();
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn same_key_same_change_returns_stored() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    let r = request("core", PauseChange::Pause(PauseCause::Jann), "a");
    let first = store.change(&r).await.unwrap();
    store
        .change(&request(
            "core",
            PauseChange::Pause(PauseCause::RedMain),
            "b",
        ))
        .await
        .unwrap();
    // Replaying "a" returns its stored result, not the current status.
    assert_eq!(store.change(&r).await.unwrap(), first);
    let n: (i64,) = sqlx::query_as("select count(*) from component_events")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(n.0, 2);
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn same_key_other_change_is_idempotency_mismatch() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    store
        .change(&request("core", PauseChange::Pause(PauseCause::Jann), "a"))
        .await
        .unwrap();
    let err = store
        .change(&request(
            "core",
            PauseChange::Pause(PauseCause::RedMain),
            "a",
        ))
        .await
        .unwrap_err();
    assert!(
        matches!(err, StoreError::IdempotencyMismatch { .. }),
        "{err:?}"
    );
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn change_notifies_loom_state() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    let mut listener = StateStore::new(db.pool().clone()).listener().await.unwrap();
    store
        .change(&request("core", PauseChange::Pause(PauseCause::Jann), "a"))
        .await
        .unwrap();
    let note = tokio::time::timeout(Duration::from_secs(5), listener.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(note.as_deref(), Some(PROJECT));
    drop(listener);
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn verify_reports_a_corrupted_state_row() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    store
        .change(&request("core", PauseChange::Pause(PauseCause::Jann), "a"))
        .await
        .unwrap();
    store.verify(PROJECT).await.unwrap();
    sqlx::query("update component_state set status = '\"active\"'::jsonb")
        .execute(db.pool())
        .await
        .unwrap();
    let err = store.verify(PROJECT).await.unwrap_err();
    assert!(matches!(err, StoreError::Diverged { .. }), "{err:?}");
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn second_open_story_of_a_kind_is_refused_but_other_kind_is_fine() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    let first = store
        .open_story(&story("core", StoryKind::Files, "CE-1"))
        .await
        .unwrap();
    assert_eq!(first.kind, StoryKind::Files);
    assert_eq!(first.rules, BTreeSet::from(["R1".to_owned()]));
    assert!(first.closed.is_none() && first.path.is_none() && !first.dropped_in_git);
    let err = store
        .open_story(&story("core", StoryKind::Files, "CE-2"))
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::StoryOpen { .. }), "{err:?}");
    store
        .open_story(&story("core", StoryKind::Settings, "CE-3"))
        .await
        .unwrap();
    store
        .open_story(&story("other", StoryKind::Files, "OT-1"))
        .await
        .unwrap();
    assert_eq!(store.open_stories(&comp("core")).await.unwrap().len(), 2);
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn story_keys_lists_every_recorded_key_of_the_project() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    let first = store
        .open_story(&story("core", StoryKind::Files, "CE-1"))
        .await
        .unwrap();
    store.close(first.id, StoryClose::Final).await.unwrap();
    store
        .open_story(&story("other", StoryKind::Settings, "OT-2"))
        .await
        .unwrap();
    let mut keys = store.story_keys(PROJECT).await.unwrap();
    keys.sort();
    assert_eq!(keys, ["CE-1", "OT-2"]);
    assert_eq!(
        store.story_keys("elsewhere").await.unwrap(),
        Vec::<String>::new()
    );
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn closed_story_allows_a_new_one() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    let first = store
        .open_story(&story("core", StoryKind::Files, "CE-1"))
        .await
        .unwrap();
    store.close(first.id, StoryClose::Final).await.unwrap();
    assert_eq!(store.open_stories(&comp("core")).await.unwrap(), []);
    store
        .open_story(&story("core", StoryKind::Files, "CE-2"))
        .await
        .unwrap();
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn to_push_and_mark_pushed() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    let s = store
        .open_story(&story("core", StoryKind::Files, "CE-1"))
        .await
        .unwrap();
    let todo = store.to_push(PROJECT).await.unwrap();
    assert_eq!(todo.len(), 1);
    assert_eq!(todo[0].id, s.id);
    assert_eq!(store.to_push("elsewhere").await.unwrap(), []);
    store
        .mark_pushed(s.id, "components/core/backlog/x.md", "abc")
        .await
        .unwrap();
    assert_eq!(store.to_push(PROJECT).await.unwrap(), []);
    let open = store.open_stories(&comp("core")).await.unwrap();
    assert_eq!(
        open[0].path.as_deref(),
        Some("components/core/backlog/x.md")
    );
    assert_eq!(open[0].blob.as_deref(), Some("abc"));
    assert!(open[0].pushed_at.is_some());
    let err = store.mark_pushed(999, "p", "b").await.unwrap_err();
    assert!(
        matches!(err, StoreError::NoSuchStory { id: 999 }),
        "{err:?}"
    );
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn to_drop_lists_passed_pushed_stories_only() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    let open = |name: &str| {
        let store = store.clone();
        let name = name.to_owned();
        async move {
            store
                .open_story(&story(&name, StoryKind::Files, &name))
                .await
                .unwrap()
                .id
        }
    };
    // a: passed and pushed -> listed. b: passed, not pushed. c: final and pushed. d: open, pushed.
    let (a, b, c, d) = (
        open("a").await,
        open("b").await,
        open("c").await,
        open("d").await,
    );
    for x in [a, c, d] {
        store.mark_pushed(x, "p", "blob").await.unwrap();
    }
    store.close(a, StoryClose::Passed).await.unwrap();
    store.close(b, StoryClose::Passed).await.unwrap();
    store.close(c, StoryClose::Final).await.unwrap();
    let list = store.to_drop(PROJECT).await.unwrap();
    assert_eq!(list.iter().map(|s| s.id).collect::<Vec<_>>(), vec![a]);
    assert_eq!(list[0].closed, Some(StoryClose::Passed));
    store.mark_dropped(a).await.unwrap();
    assert_eq!(store.to_drop(PROJECT).await.unwrap(), []);
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn passed_unpushed_lists_stories_whose_push_was_never_recorded() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    let mut ids = Vec::new();
    for name in ["a", "b", "c", "d"] {
        let s = store
            .open_story(&story(name, StoryKind::Files, name))
            .await
            .unwrap();
        ids.push(s.id);
    }
    let (a, b, c, d) = (ids[0], ids[1], ids[2], ids[3]);
    // a, b: passed, not pushed -> listed. c: passed and pushed. d: final, not pushed.
    store.mark_pushed(c, "p", "blob").await.unwrap();
    store.close(a, StoryClose::Passed).await.unwrap();
    store.close(b, StoryClose::Passed).await.unwrap();
    store.close(c, StoryClose::Passed).await.unwrap();
    store.close(d, StoryClose::Final).await.unwrap();
    let list = store.passed_unpushed(PROJECT).await.unwrap();
    assert_eq!(list.iter().map(|s| s.id).collect::<Vec<_>>(), vec![a, b]);
    assert_eq!(store.passed_unpushed("elsewhere").await.unwrap(), []);

    // a was pushed after all: recorded now, it is one to drop.
    store.mark_pushed(a, "p", "blob").await.unwrap();
    let to_drop: Vec<i64> = store
        .to_drop(PROJECT)
        .await
        .unwrap()
        .iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(to_drop, vec![a, c]);
    // b never reached git: settled, it is listed no more.
    store.settle_unpushed(b).await.unwrap();
    assert_eq!(store.passed_unpushed(PROJECT).await.unwrap(), []);
    for not_passed_unpushed in [c, d] {
        let err = store
            .settle_unpushed(not_passed_unpushed)
            .await
            .unwrap_err();
        assert!(matches!(err, StoreError::NoSuchStory { .. }), "{err:?}");
    }
    db.drop_db().await.unwrap();
}
