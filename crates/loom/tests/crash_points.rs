//! Every named crash point of a move and a flush is reached.
//!
//! The registry of `fail` is global to the process, so this is a test binary of its own: no other
//! test runs here to hit the callbacks.

mod common;
#[path = "common/world.rs"]
mod world;
#[path = "common/world_ops.rs"]
mod world_ops;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use common::{BRANCH, TestError};
use fail::FailScenario;
use loom::state_sync::{
    BoxFuture, CRASH_POINTS as SYNC_POINTS, Clock, FlushOutcome, StateSync, SyncConfig,
};
use loom_core::state::{Actor, Cause, EpicState, ItemKind, ItemRef};
use loom_store::state::{CRASH_POINTS as STORE_POINTS, MoveRequest, StateStore, Target};
use loom_store::testing::TestDb;
use world::World;

/// A clock whose sleeps return at once.
struct InstantClock;

impl Clock for InstantClock {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn sleep(&self, _d: Duration) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

// AC: TU-02.4
#[tokio::test]
async fn crash_points_are_listed() -> Result<(), TestError> {
    let scenario = FailScenario::setup();
    let hits: Arc<Mutex<BTreeMap<&str, Arc<AtomicUsize>>>> = Arc::default();
    for name in STORE_POINTS.iter().chain(SYNC_POINTS) {
        let count = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&count);
        fail::cfg_callback(*name, move || {
            seen.fetch_add(1, Ordering::SeqCst);
        })
        .map_err(|e| format!("cannot configure {name}: {e}"))?;
        hits.lock()
            .map_err(|e| format!("poisoned: {e}"))?
            .insert(name, count);
    }

    let db = TestDb::create().await?;
    let world = World::new()?;
    let store = StateStore::new(db.pool().clone());
    store
        .apply(&MoveRequest {
            item: ItemRef {
                project: "shop".into(),
                kind: ItemKind::Epic,
                key: "SH-1".into(),
                component: "web".into(),
                epic: None,
            },
            to: Target::Epic(EpicState::Intake),
            actor: Actor::Loom,
            cause: Cause::Scripted { note: "t".into() },
            idempotency_key: "a".into(),
        })
        .await?;
    let sync = StateSync::new(
        store,
        SyncConfig {
            project: "shop".into(),
            clone: world.sync.clone(),
            remote: "origin".into(),
            branch: BRANCH.into(),
            interval: Duration::from_secs(60),
        },
        Arc::new(InstantClock),
    );
    let base = world.head()?;
    sync.flush().await?;

    // The flush committed and pushed: the remote has Loom's commit, with the state on it.
    assert_eq!(world.paths_since(&base, "loom")?, ["_state/web/SH-1.toml"]);
    let text = world.show("_state/web/SH-1.toml")?;
    assert!(text.contains("intake"), "{text}");
    // Jann pushes meanwhile: the next flush fetches the push and finds nothing to commit.
    world.jann_pushes(&[("notes.md", Some("x"))])?;
    assert_eq!(sync.flush().await?, FlushOutcome::Unchanged);

    for (name, count) in hits.lock().map_err(|e| format!("poisoned: {e}"))?.iter() {
        assert!(count.load(Ordering::SeqCst) >= 1, "{name} was not hit");
    }
    db.drop_db().await?;
    scenario.teardown();
    Ok(())
}
