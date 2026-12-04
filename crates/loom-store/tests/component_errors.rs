//! How the component store reports what it can't do: races, tampered rows and a failing
//! database, against a throwaway PostgreSQL.

use std::collections::BTreeSet;
use std::time::Duration;

use loom_core::component::{ComponentRef, ComponentStatus, PauseCause, PauseKind, StoryKind};
use loom_core::state::Actor;
use loom_store::StoreError;
use loom_store::component::{
    ComponentStore, NewComplianceStory, PauseChange, PauseRequest, StoryClose,
};
use loom_store::testing::TestDb;

fn comp(project: &str, name: &str) -> ComponentRef {
    ComponentRef {
        project: project.into(),
        component: name.into(),
    }
}

fn request(project: &str, name: &str, change: PauseChange, key: &str) -> PauseRequest {
    PauseRequest {
        component: comp(project, name),
        change,
        actor: Actor::Loom,
        idempotency_key: key.into(),
    }
}

fn jann(project: &str, key: &str) -> PauseRequest {
    request(project, "core", PauseChange::Pause(PauseCause::Jann), key)
}

fn story(project: &str, kind: StoryKind, key: &str) -> NewComplianceStory {
    NewComplianceStory {
        component: comp(project, "core"),
        kind,
        key: key.into(),
        rules: BTreeSet::from(["R1".to_owned()]),
        text: "body".into(),
    }
}

async fn run(db: &TestDb, sql: &str) -> Result<(), sqlx::Error> {
    sqlx::query(sql).execute(db.pool()).await.map(drop)
}

/// Pauses `core` of `project` for Jann, then clears it: two events.
async fn two_events(store: &ComponentStore, project: &str) -> Result<(), StoreError> {
    store.change(&jann(project, "a")).await?;
    store
        .change(&request(
            project,
            "core",
            PauseChange::Clear(PauseKind::Jann),
            "b",
        ))
        .await?;
    Ok(())
}

fn assert_diverged(err: &StoreError, project: &str, needle: &str) {
    assert!(
        matches!(err, StoreError::Diverged { item, detail }
            if item == &format!("{project}/core") && detail.contains(needle)),
        "{project}: {err:?}"
    );
}

// AC: TU-06.4
#[tokio::test]
async fn verify_finds_every_kind_of_divergence() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    for project in ["seq", "stored", "orphan", "lost"] {
        two_events(&store, project).await.unwrap();
        store.verify(project).await.unwrap();
    }
    run(
        &db,
        "update component_events set seq = 3 where project = 'seq' and seq = 2",
    )
    .await
    .unwrap();
    run(
        &db,
        "update component_events set status = '\"active\"'::jsonb \
         where project = 'stored' and seq = 1",
    )
    .await
    .unwrap();
    run(&db, "delete from component_events where project = 'orphan'")
        .await
        .unwrap();
    run(&db, "delete from component_state where project = 'lost'")
        .await
        .unwrap();

    let cases = [
        ("seq", "event seq 3 follows 1"),
        ("stored", "the fold gives"),
        ("orphan", "current status without events"),
        ("lost", "events without a current status"),
    ];
    for (project, needle) in cases {
        assert_diverged(&store.verify(project).await.unwrap_err(), project, needle);
    }
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn an_unreadable_event_is_corrupt() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    for project in ["pause", "clear", "kind"] {
        two_events(&store, project).await.unwrap();
    }
    run(
        &db,
        "update component_events set cause = '{\"no\": 1}'::jsonb where project = 'pause' and seq = 1",
    )
    .await
    .unwrap();
    run(
        &db,
        "update component_events set cause = '\"nobody\"'::jsonb where project = 'clear' and seq = 2",
    )
    .await
    .unwrap();
    run(
        &db,
        "alter table component_events drop constraint component_events_kind_check",
    )
    .await
    .unwrap();
    run(
        &db,
        "update component_events set kind = 'resume' where project = 'kind' and seq = 2",
    )
    .await
    .unwrap();

    let cases = [
        ("pause", "unreadable pause cause"),
        ("clear", "unreadable clear kind"),
        ("kind", "unknown event kind resume"),
    ];
    for (project, needle) in cases {
        let err = store.verify(project).await.unwrap_err();
        assert!(
            matches!(&err, StoreError::Corrupt { item, detail }
                if item == &format!("{project}/core") && detail.contains(needle)),
            "{project}: {err:?}"
        );
    }
    // A replay reads the stored event too, and finds it unreadable.
    let err = store.change(&jann("pause", "a")).await.unwrap_err();
    assert!(matches!(err, StoreError::Corrupt { .. }), "{err:?}");
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn a_taken_seq_is_a_conflict() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    // An event 1 without a current status: the first change collides with it.
    run(
        &db,
        "insert into component_events \
         (project, component, seq, kind, cause, status, actor, idempotency_key) \
         values ('p', 'core', 1, 'pause', '\"jann\"', '\"active\"', 'loom', 'other')",
    )
    .await
    .unwrap();
    let err = store.change(&jann("p", "mine")).await.unwrap_err();
    assert!(
        matches!(&err, StoreError::Conflict { key } if key == "core"),
        "{err:?}"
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

// AC: TU-06.4
#[tokio::test]
async fn a_racing_idempotency_key_is_a_conflict() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    // Another transaction holds the key uncommitted (for another component), so `change` does
    // not see it and waits at the insert until the key is committed.
    let mut holder = db.pool().begin().await.unwrap();
    sqlx::query(
        "insert into component_events \
         (project, component, seq, kind, cause, status, actor, idempotency_key) \
         values ('p', 'web', 1, 'pause', '\"jann\"', '[\"jann\"]', 'loom', 'shared')",
    )
    .execute(&mut *holder)
    .await
    .unwrap();
    let task = tokio::spawn({
        let store = store.clone();
        async move { store.change(&jann("p", "shared")).await }
    });
    assert!(wait_for_lock_waiter(&db).await.unwrap());
    holder.commit().await.unwrap();
    let err = task.await.unwrap().unwrap_err();
    assert!(
        matches!(&err, StoreError::Conflict { key } if key == "shared"),
        "{err:?}"
    );
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn a_key_that_raced_on_a_known_component_returns_the_stored_status() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    store.change(&jann("p", "first")).await.unwrap();

    // The "winner": holds the component's row lock, stores the change under the key, commits.
    let mut holder = db.pool().begin().await.unwrap();
    sqlx::query("select 1 from component_state where component = 'core' for update")
        .execute(&mut *holder)
        .await
        .unwrap();
    let clear = request("p", "core", PauseChange::Clear(PauseKind::Jann), "raced");
    let loser = tokio::spawn({
        let store = store.clone();
        let clear = clear.clone();
        async move { store.change(&clear).await }
    });
    assert!(wait_for_lock_waiter(&db).await.unwrap());
    sqlx::query(
        "insert into component_events \
         (project, component, seq, kind, cause, status, actor, idempotency_key) \
         values ('p', 'core', 2, 'clear', '\"jann\"', '\"active\"', 'loom', 'raced')",
    )
    .execute(&mut *holder)
    .await
    .unwrap();
    sqlx::query("update component_state set status = '\"active\"', seq = 2")
        .execute(&mut *holder)
        .await
        .unwrap();
    holder.commit().await.unwrap();

    assert_eq!(loser.await.unwrap().unwrap(), ComponentStatus::Active);
    let events: i64 = sqlx::query_scalar("select count(*) from component_events")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(events, 2);
    store.verify("p").await.unwrap();
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn other_insert_errors_are_database_errors() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    // A unique violation of a constraint `change` does not know, and a plain failure.
    for (code, constraint) in [("23505", "some_other_key"), ("P0001", "")] {
        run(
            &db,
            &format!(
                "create or replace function refuse() returns trigger language plpgsql as $$ \
                 begin raise exception 'refused' using errcode = '{code}', \
                 constraint = '{constraint}'; end $$"
            ),
        )
        .await
        .unwrap();
        run(&db, "drop trigger if exists refuse on component_events")
            .await
            .unwrap();
        run(
            &db,
            "create trigger refuse before insert on component_events \
             for each row execute function refuse()",
        )
        .await
        .unwrap();
        let err = store.change(&jann("p", "one")).await.unwrap_err();
        assert!(matches!(err, StoreError::Database(_)), "{err:?}");
    }
    assert_eq!(
        store.status(&comp("p", "core")).await.unwrap(),
        ComponentStatus::Active
    );
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn an_unreadable_story_is_corrupt() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    store
        .open_story(&story("p", StoryKind::Files, "CE-1"))
        .await
        .unwrap();
    run(
        &db,
        "alter table compliance_stories drop constraint compliance_stories_kind_check",
    )
    .await
    .unwrap();
    run(&db, "update compliance_stories set kind = 'docs'")
        .await
        .unwrap();
    for err in [
        store.open_stories(&comp("p", "core")).await.unwrap_err(),
        store.to_push("p").await.unwrap_err(),
    ] {
        assert!(
            matches!(&err, StoreError::Corrupt { item, detail }
                if item == "p/story/CE-1" && detail.contains("unknown story kind docs")),
            "{err:?}"
        );
    }
    db.drop_db().await.unwrap();
}

// AC: TU-06.4
#[tokio::test]
async fn a_failing_database_is_a_database_error_everywhere() {
    let db = TestDb::create().await.unwrap();
    let store = ComponentStore::new(db.pool().clone());
    run(
        &db,
        "drop table compliance_stories, component_state, component_events",
    )
    .await
    .unwrap();
    let c = comp("p", "core");
    let new = story("p", StoryKind::Files, "CE-1");
    let errors = [
        store.change(&jann("p", "a")).await.err(),
        store.status(&c).await.err(),
        store.snapshot("p").await.err(),
        store.verify("p").await.err(),
        store.open_story(&new).await.err(),
        store.open_stories(&c).await.err(),
        store.story_keys("p").await.err(),
        store.to_push("p").await.err(),
        store.mark_pushed(1, "x", "y").await.err(),
        store.close(1, StoryClose::Final).await.err(),
        store.to_drop("p").await.err(),
        store.passed_unpushed("p").await.err(),
        store.settle_unpushed(1).await.err(),
        store.mark_dropped(1).await.err(),
    ];
    for (n, err) in errors.into_iter().enumerate() {
        assert!(matches!(err, Some(StoreError::Database(_))), "{n}: {err:?}");
    }
    db.drop_db().await.unwrap();
}
