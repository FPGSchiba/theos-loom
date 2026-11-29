//! The log line of an applied move. Apart from `state.rs`: the global callsite cache of `tracing`
//! would otherwise keep the line off when a parallel test runs it without a subscriber.

use loom_core::state::{Actor, Cause, ItemKind, ItemRef, StoryState};
use loom_store::state::{MoveRequest, StateStore, Target};
use loom_store::testing::TestDb;

/// A log writer that keeps what it is given.
#[derive(Clone, Default)]
struct Captured(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// AC: TU-02.2
#[tokio::test]
async fn an_applied_move_is_logged() {
    let log = Captured::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer({
            let log = log.clone();
            move || log.clone()
        })
        .with_ansi(false)
        .finish();
    let guard = tracing::subscriber::set_default(subscriber);
    let db = TestDb::create().await.unwrap();
    let store = StateStore::new(db.pool().clone());
    let request = MoveRequest {
        item: ItemRef {
            project: "theos".into(),
            kind: ItemKind::Story,
            key: "ED-2".into(),
            component: "core".into(),
            epic: None,
        },
        to: Target::Story(StoryState::Queued),
        actor: Actor::Loom,
        cause: Cause::Scripted { note: "t".into() },
        idempotency_key: "one".into(),
    };
    store.apply(&request).await.unwrap();
    drop(guard);
    let text = String::from_utf8(log.0.lock().unwrap().clone()).unwrap();
    assert!(
        text.contains("state move applied") && text.contains("item=ED-2"),
        "{text}"
    );
    db.drop_db().await.unwrap();
}
