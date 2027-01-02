//! A worker's text may hold any character, and PostgreSQL's `text` and `jsonb` take no NUL. Every
//! write that can carry such a text stores it all the same: a run whose record cannot be written could
//! never be settled (spec P05 §11.4).

use loom_core::fault::{Fault, Place};
use loom_core::kit::{
    AskDecider, AskKind, BRIEF_FORMAT, Brief, DecidedBy, DeciderReply, Outcome, PLAN_ROOT, Role,
};
use loom_core::reconcile::holds::StepKind;
use loom_core::run::{RunEvent, RunId, StopCause};
use loom_core::state::{Actor, Cause, EpicState, ItemKind, ItemRef, Target};
use loom_store::StoreError;
use loom_store::holds::{HoldStore, NextTry};
use loom_store::runs::{DeciderCall, NewRun, RunEnd, RunInputs, RunRepo, RunStore};
use loom_store::state::{MoveRequest, StateStore};
use loom_store::testing::TestDb;
use serde_json::json;
use time::OffsetDateTime;

/// What a worker wrote, and how it is stored.
const WROTE: &str = "a\0b";
const STORED: &str = "a\u{fffd}b";

fn epic() -> ItemRef {
    ItemRef {
        project: "p".into(),
        kind: ItemKind::Epic,
        key: "E".into(),
        component: "c".into(),
        epic: None,
    }
}

async fn started(store: &RunStore) -> Result<RunId, StoreError> {
    let id = RunId::new();
    let run = NewRun {
        id,
        item: epic(),
        role: Role::Slicer,
        attempt: 1,
        kit_ref: "v1".into(),
        kit_version: "1.0.0".into(),
        branch: "b".into(),
        base_commit: "base".into(),
        inputs: RunInputs {
            prompt: WROTE.into(),
            brief: Brief {
                format: BRIEF_FORMAT,
                role: Role::Slicer,
                run_id: id,
                story_runs: vec![],
                plan_root: PLAN_ROOT.into(),
                story: None,
                design_path: None,
                plan_path: None,
                output_dir: None,
                epic: None,
                decider_tool: "t".into(),
            },
            repo: RunRepo {
                url: "https://example.test/o/r".into(),
                slug: "o/r".into(),
                default_branch: "main".into(),
            },
            mounts: vec![],
            plan_files: vec![],
        },
    };
    store.start(&run).await?;
    Ok(id)
}

// AC: TU-05.4
#[tokio::test]
async fn every_stage_of_a_run_is_stored_whatever_its_worker_wrote() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = started(&store).await.unwrap();
    let fault = |what: &str| StopCause::Loom {
        fault: Fault::new(Place::Host, what),
        worked: true,
    };
    let report = json!({"failures": [{"check": "role", "what": WROTE}]});
    let clean = json!({"failures": [{"check": "role", "what": STORED}]});
    let end = RunEnd {
        stop_cause: fault(WROTE),
        verdict: Some(report.clone()),
        cli_version: Some(WROTE.into()),
        image_id: Some(WROTE.into()),
        head_commit: None,
        worked: true,
    };

    store.end(run, &end).await.unwrap();
    // A name can hold one too.
    let log = json!([{"at": WROTE, WROTE: [1, WROTE]}]);
    store.captured(run, "abc", "d1", &log).await.unwrap();

    let row = store.get(run).await.unwrap().unwrap();
    assert_eq!(row.inputs.prompt, STORED);
    assert_eq!(row.stop_cause, Some(fault(STORED)));
    assert_eq!(row.verdict, Some(clean.clone()));
    assert_eq!(row.cli_version.as_deref(), Some(STORED));
    assert_eq!(row.image_id.as_deref(), Some(STORED));
    assert_eq!(
        row.build_log,
        Some(json!([{"at": STORED, STORED: [1, STORED]}]))
    );
    store.set_verdict(run, &report).await.unwrap();
    let judged = store.get(run).await.unwrap().unwrap();
    assert_eq!(judged.verdict, Some(clean.clone()));
    store
        .capture_failed(run, &fault(WROTE), &report)
        .await
        .unwrap();
    let failed = store.get(run).await.unwrap().unwrap();
    assert_eq!(failed.stop_cause, Some(fault(STORED)));
    assert_eq!(failed.verdict, Some(clean));
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn an_event_and_a_decider_call_are_stored_whatever_they_say() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = started(&store).await.unwrap();
    let version = |version: &str| RunEvent::CliVersion {
        version: version.into(),
    };
    let call = |text: &str| DeciderCall {
        seq: 1,
        ask: AskDecider {
            kind: AskKind::Question,
            question: text.into(),
            context: text.into(),
            options: vec![],
            recommendation: None,
            reason: None,
            document: None,
        },
        reply: Some(DeciderReply {
            outcome: Outcome::Answered,
            answer: text.into(),
            reasons: vec![],
            decided_by: DecidedBy::StandIn,
        }),
        error: Some(text.into()),
        story: "S".into(),
        document_sha256: None,
        // The document's bytes are kept as they are: their hash is what was approved.
        document: Some(WROTE.into()),
        builder_check: Some(text.into()),
        at: OffsetDateTime::UNIX_EPOCH,
        unanswered: false,
    };

    store.event(run, 1, &version(WROTE)).await.unwrap();
    store.call(run, &call(WROTE)).await.unwrap();

    assert_eq!(store.events(run).await.unwrap(), [version(STORED)]);
    assert_eq!(store.calls(run).await.unwrap(), [call(STORED)]);
    db.drop_db().await.unwrap();
}

// A block's note quotes what a run did, and a hold says what a tool printed.
// AC: TU-05.4
#[tokio::test]
async fn a_move_and_a_hold_are_stored_whatever_their_cause_quotes() {
    let db = TestDb::create().await.unwrap();
    let state = StateStore::new(db.pool().clone());
    let noted = |note: &str| Cause::Scripted { note: note.into() };
    let request = MoveRequest {
        item: epic(),
        to: Target::Epic(EpicState::Intake),
        actor: Actor::Loom,
        cause: noted(WROTE),
        idempotency_key: "k".into(),
    };

    let event = state.apply(&request).await.unwrap();

    assert_eq!(event.cause, noted(STORED));
    // The same move asked again is the same move.
    assert_eq!(state.apply(&request).await.unwrap(), event);
    let holds = HoldStore::new(db.pool().clone(), std::time::Duration::from_secs(60));
    let fault = Fault::new(Place::Host, WROTE);
    let hold = holds
        .fail(&fault, StepKind::Settle, NextTry::Gap, 1)
        .await
        .unwrap();
    assert_eq!(hold.what, STORED);
    db.drop_db().await.unwrap();
}
