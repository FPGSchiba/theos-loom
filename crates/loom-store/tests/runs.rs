//! Behaviour of the run records and seen items against a throwaway PostgreSQL.

use loom_core::kit::{
    AskDecider, AskKind, BRIEF_FORMAT, Brief, DecidedBy, DeciderReply, Outcome, PLAN_ROOT, Role,
};
use loom_core::run::{RunEvent, RunId, StopCause};
use loom_core::state::{Actor, Cause, ItemKind, ItemRef, StoryState};
use loom_store::runs::{DeciderCall, NewRun, PrState, RunEnd, RunInputs, RunStore};
use loom_store::seen::SeenStore;
use loom_store::state::{MoveRequest, StateStore, Target};
use loom_store::testing::TestDb;
use time::{Duration, OffsetDateTime};

const PROJECT: &str = "theos";

fn story(key: &str) -> ItemRef {
    ItemRef {
        project: PROJECT.into(),
        kind: ItemKind::Story,
        key: key.into(),
        component: "core".into(),
        epic: None,
    }
}

fn inputs(run: RunId) -> RunInputs {
    RunInputs {
        prompt: "do the story".into(),
        brief: Brief {
            format: BRIEF_FORMAT,
            role: Role::Implementer,
            run_id: run,
            story_runs: vec![run],
            plan_root: PLAN_ROOT.into(),
            story: None,
            design_path: None,
            plan_path: None,
            output_dir: None,
            epic: None,
            decider_tool: "mcp__loom__ask_decider".into(),
        },
        mounts: vec![("/plan/story.md".into(), "ab12".into())],
    }
}

fn new_run(key: &str, started_at: OffsetDateTime) -> NewRun {
    let id = RunId::new();
    NewRun {
        id,
        item: story(key),
        role: Role::Implementer,
        attempt: 1,
        started_at,
        kit_ref: "v1".into(),
        kit_version: "1.2.3".into(),
        branch: format!("loom/{key}"),
        base_commit: "base".into(),
        inputs: inputs(id),
    }
}

fn at(seconds: i64) -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::seconds(seconds)
}

fn ask() -> AskDecider {
    AskDecider {
        kind: AskKind::Question,
        question: "which?".into(),
        context: "ctx".into(),
        options: vec![],
        recommendation: None,
        reason: None,
        document: None,
    }
}

async fn queue(state: &StateStore, key: &str, idem: &str) -> Result<(), loom_store::StoreError> {
    state
        .apply(&MoveRequest {
            item: story(key),
            to: Target::Story(StoryState::Queued),
            actor: Actor::Loom,
            cause: Cause::Scripted { note: "t".into() },
            idempotency_key: idem.into(),
        })
        .await
        .map(|_| ())
}

#[tokio::test]
async fn a_run_reads_back_equal_with_events_calls_and_end() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1", at(1_000));
    store.start(&run).await.unwrap();
    let events = [
        RunEvent::Image { id: "img".into() },
        RunEvent::CliVersion {
            version: "2.0".into(),
        },
        RunEvent::AuthFailed {
            message: "no".into(),
        },
    ];
    for (i, e) in events.iter().enumerate() {
        store
            .event(run.id, i32::try_from(i).unwrap() + 1, e)
            .await
            .unwrap();
    }
    let call = DeciderCall {
        seq: 1,
        ask: ask(),
        reply: Some(DeciderReply {
            outcome: Outcome::Answered,
            answer: "a".into(),
            reasons: vec!["r".into()],
            decided_by: DecidedBy::Decider,
        }),
        error: None,
        head: "abc".into(),
        at: at(1_010),
    };
    let failed = DeciderCall {
        seq: 2,
        reply: None,
        error: Some("down".into()),
        ..call.clone()
    };
    store.call(run.id, &call).await.unwrap();
    store.call(run.id, &failed).await.unwrap();
    let end = RunEnd {
        ended_at: at(1_100),
        stop_cause: StopCause::Failed { exit_code: Some(2) },
        verdict: Some(serde_json::json!({"passed": false})),
        cli_version: Some("2.0".into()),
        image_id: Some("img".into()),
        head_commit: Some("head".into()),
    };
    store.end(run.id, &end).await.unwrap();

    assert_eq!(store.events(run.id).await.unwrap(), events);
    assert_eq!(store.calls(run.id).await.unwrap(), vec![call, failed]);
    let row = store.get(run.id).await.unwrap().unwrap();
    assert_eq!(row.id, run.id);
    assert_eq!(row.key.as_str(), "ED-1");
    assert_eq!(row.role, Role::Implementer);
    assert_eq!(row.attempt, 1);
    assert_eq!(row.started_at, at(1_000));
    assert_eq!(row.ended_at, Some(at(1_100)));
    assert_eq!(row.stop_cause, Some(end.stop_cause));
    assert_eq!(row.verdict, end.verdict);
    assert_eq!(
        (row.kit_ref.as_str(), row.kit_version.as_str()),
        ("v1", "1.2.3")
    );
    assert_eq!(row.cli_version.as_deref(), Some("2.0"));
    assert_eq!(row.image_id.as_deref(), Some("img"));
    assert_eq!(row.branch, "loom/ED-1");
    assert_eq!(row.base_commit, "base");
    assert_eq!(row.head_commit.as_deref(), Some("head"));
    db.drop_db().await.unwrap();
}

// AC: TU-05.5
#[tokio::test]
async fn the_inputs_of_a_run_are_stored_and_read_back() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1", at(1_000));
    store.start(&run).await.unwrap();
    let row = store.get(run.id).await.unwrap().unwrap();
    assert_eq!(row.inputs, run.inputs);
    assert_eq!(row.inputs.prompt, "do the story");
    assert_eq!(
        row.inputs.mounts,
        vec![("/plan/story.md".to_owned(), "ab12".to_owned())]
    );
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn runs_of_returns_only_runs_since_the_last_move_to_queued() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let state = StateStore::new(db.pool().clone());
    let now = OffsetDateTime::now_utc();
    let before = new_run("ED-1", now - Duration::hours(1));
    let other = new_run("ED-2", now + Duration::minutes(1));
    store.start(&before).await.unwrap();
    store.start(&other).await.unwrap();
    // Never queued: all of its runs count.
    let all = store.runs_of(PROJECT, "ED-1").await.unwrap();
    assert_eq!(all.len(), 1);
    queue(&state, "ED-1", "q1").await.unwrap();
    let after = new_run("ED-1", now + Duration::minutes(1));
    store.start(&after).await.unwrap();
    let runs = store.runs_of(PROJECT, "ED-1").await.unwrap();
    assert_eq!(
        runs.iter().map(|r| r.id).collect::<Vec<_>>(),
        vec![after.id]
    );
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn open_lists_runs_without_an_end() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let a = new_run("ED-1", at(1_000));
    let b = new_run("ED-2", at(2_000));
    store.start(&a).await.unwrap();
    store.start(&b).await.unwrap();
    store
        .end(
            a.id,
            &RunEnd {
                ended_at: at(1_500),
                stop_cause: StopCause::Completed,
                verdict: None,
                cli_version: None,
                image_id: None,
                head_commit: None,
            },
        )
        .await
        .unwrap();
    let open = store.open().await.unwrap();
    assert_eq!(open.iter().map(|r| r.id).collect::<Vec<_>>(), vec![b.id]);
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn a_story_pr_is_recorded_and_changes_state() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1", at(1_000));
    store.start(&run).await.unwrap();
    assert!(store.pr_for("o/n", 7).await.unwrap().is_none());
    store.pr("o/n", 7, &story("ED-1"), run.id).await.unwrap();
    let pr = store.pr_for("o/n", 7).await.unwrap().unwrap();
    assert_eq!(
        (pr.story.as_str(), pr.run, pr.state),
        ("ED-1", run.id, PrState::Open)
    );
    store.pr_state("o/n", 7, PrState::Merged).await.unwrap();
    let pr = store.pr_for("o/n", 7).await.unwrap().unwrap();
    assert_eq!(pr.state, PrState::Merged);
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn seen_items_round_trip() {
    let db = TestDb::create().await.unwrap();
    let seen = SeenStore::new(db.pool().clone());
    assert_eq!(seen.get(PROJECT, "ED-1").await.unwrap(), None);
    seen.set(PROJECT, "ED-1", "h1").await.unwrap();
    seen.set(PROJECT, "ED-1", "h2").await.unwrap();
    assert_eq!(
        seen.get(PROJECT, "ED-1").await.unwrap().as_deref(),
        Some("h2")
    );
    assert_eq!(seen.get(PROJECT, "ED-2").await.unwrap(), None);
    db.drop_db().await.unwrap();
}
