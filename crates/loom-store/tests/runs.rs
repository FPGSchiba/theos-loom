//! Behaviour of the run records and seen items against a throwaway PostgreSQL.

use loom_core::kit::{
    AskDecider, AskKind, BRIEF_FORMAT, Brief, DecidedBy, DeciderReply, Outcome, PLAN_ROOT, Role,
};
use loom_core::run::{RunEvent, RunId, StopCause};
use loom_core::state::{Actor, Cause, ItemKind, ItemRef, StoryState};
use loom_store::runs::{DeciderCall, NewRun, PrState, RunEnd, RunInputs, RunRepo, RunStore};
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
        repo: RunRepo {
            url: "https://example.test/o/r".into(),
            slug: "o/r".into(),
            default_branch: "main".into(),
        },
        mounts: vec![("/plan/story.md".into(), "ab12".into())],
        plan_files: vec![("story.md".into(), "cd34".into())],
    }
}

fn new_run(key: &str) -> NewRun {
    let id = RunId::new();
    NewRun {
        id,
        item: story(key),
        role: Role::Implementer,
        attempt: 1,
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
    let run = new_run("ED-1");
    let started = store.start(&run).await.unwrap();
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
        story: "ED-1".into(),
        document_sha256: Some("ab".into()),
        document: Some(b"doc".to_vec()),
        builder_check: Some("Nothing important left.".into()),
        at: at(1_010),
        unanswered: false,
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
        stop_cause: StopCause::Failed { exit_code: Some(2) },
        verdict: Some(serde_json::json!({"passed": false})),
        cli_version: Some("2.0".into()),
        image_id: Some("img".into()),
        head_commit: Some("head".into()),
        worked: true,
    };
    let ended = store.end(run.id, &end).await.unwrap().unwrap();

    assert_eq!(store.events(run.id).await.unwrap(), events);
    assert_eq!(
        store.calls(run.id).await.unwrap(),
        vec![call.clone(), failed]
    );
    assert!(!store.escalated(run.id).await.unwrap());
    let escalated = DeciderCall {
        seq: 3,
        reply: call.reply.clone().map(|r| DeciderReply {
            outcome: Outcome::Escalated,
            ..r
        }),
        ..call
    };
    store.call(run.id, &escalated).await.unwrap();
    assert!(escalated.escalated() && store.escalated(run.id).await.unwrap());
    let row = store.get(run.id).await.unwrap().unwrap();
    assert_eq!(row.id, run.id);
    assert_eq!(row.key.as_str(), "ED-1");
    assert_eq!(row.role, Role::Implementer);
    assert_eq!(row.attempt, 1);
    assert_eq!(row.started_at, started);
    // Both times come from the database's clock.
    assert_eq!(row.ended_at, Some(ended));
    assert!(ended >= started);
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
    let run = new_run("ED-1");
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
    let before = new_run("ED-1");
    let other = new_run("ED-2");
    store.start(&before).await.unwrap();
    store.start(&other).await.unwrap();
    // Never queued: all of its runs count.
    let all = store.runs_of(PROJECT, "ED-1").await.unwrap();
    assert_eq!(all.len(), 1);
    queue(&state, "ED-1", "q1").await.unwrap();
    let after = new_run("ED-1");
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
    let a = new_run("ED-1");
    let b = new_run("ED-2");
    store.start(&a).await.unwrap();
    store.start(&b).await.unwrap();
    store
        .end(
            a.id,
            &RunEnd {
                stop_cause: StopCause::Completed,
                verdict: None,
                cli_version: None,
                image_id: None,
                head_commit: None,
                worked: true,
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
    let run = new_run("ED-1");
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

async fn exec(db: &TestDb, sql: &str) -> Result<(), sqlx::Error> {
    sqlx::query(sql).execute(db.pool()).await.map(|_| ())
}

fn is_corrupt(error: Option<loom_store::StoreError>, needle: &str) -> bool {
    matches!(error, Some(loom_store::StoreError::Corrupt { detail, .. }) if detail.contains(needle))
}

fn end_completed() -> RunEnd {
    RunEnd {
        stop_cause: StopCause::Completed,
        verdict: None,
        cli_version: None,
        image_id: None,
        head_commit: None,
        worked: true,
    }
}

fn plain_call() -> DeciderCall {
    DeciderCall {
        seq: 1,
        ask: ask(),
        reply: None,
        error: Some("down".into()),
        story: "ED-1".into(),
        document_sha256: None,
        document: None,
        builder_check: None,
        at: at(5),
        unanswered: false,
    }
}

#[tokio::test]
async fn a_pr_goes_through_every_state() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1");
    store.start(&run).await.unwrap();
    store.pr("o/n", 1, &story("ED-1"), run.id).await.unwrap();
    for state in [PrState::Closed, PrState::Open, PrState::Merged] {
        store.pr_state("o/n", 1, state).await.unwrap();
        let pr = store.pr_for("o/n", 1).await.unwrap().unwrap();
        assert_eq!(pr.state, state);
        assert_eq!((pr.repo.as_str(), pr.number), ("o/n", 1));
        assert_eq!(pr.project, PROJECT);
    }
    // An unknown pull request changes nothing and is no error.
    store.pr_state("o/n", 99, PrState::Closed).await.unwrap();
    assert!(store.pr_for("o/n", 99).await.unwrap().is_none());
    // A pull request recorded twice is refused.
    assert!(store.pr("o/n", 1, &story("ED-1"), run.id).await.is_err());
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn a_pr_with_an_unknown_state_is_corrupt() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1");
    store.start(&run).await.unwrap();
    store.pr("o/n", 3, &story("ED-1"), run.id).await.unwrap();
    exec(
        &db,
        "alter table story_prs drop constraint story_prs_state_check",
    )
    .await
    .unwrap();
    exec(&db, "update story_prs set state = 'weird'")
        .await
        .unwrap();
    let error = store.pr_for("o/n", 3).await.err();
    assert!(is_corrupt(error, "unknown state `weird`"));
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn a_pr_number_beyond_bigint_is_corrupt() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1");
    let big = u64::MAX;
    assert!(is_corrupt(
        store.pr("o/n", big, &story("ED-1"), run.id).await.err(),
        "bigint"
    ));
    assert!(is_corrupt(store.pr_for("o/n", big).await.err(), "bigint"));
    assert!(is_corrupt(
        store.pr_state("o/n", big, PrState::Open).await.err(),
        "bigint"
    ));
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn a_run_row_this_loom_does_not_understand_is_corrupt() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1");
    store.start(&run).await.unwrap();
    assert!(store.get(RunId::new()).await.unwrap().is_none());

    exec(&db, "update runs set attempt = -1").await.unwrap();
    let error = store.get(run.id).await.err();
    assert!(matches!(
        error,
        Some(loom_store::StoreError::Corrupt { .. })
    ));
    assert!(store.open().await.is_err());
    assert!(store.runs_of(PROJECT, "ED-1").await.is_err());

    exec(&db, "update runs set attempt = 1").await.unwrap();
    exec(&db, "alter table runs drop constraint runs_role_check")
        .await
        .unwrap();
    exec(&db, "update runs set role = 'janitor'").await.unwrap();
    let error = store.get(run.id).await.err();
    assert!(matches!(
        error,
        Some(loom_store::StoreError::Corrupt { .. })
    ));

    exec(&db, "alter table runs drop constraint runs_kind_check")
        .await
        .unwrap();
    exec(&db, "update runs set kind = 'saga'").await.unwrap();
    let error = store.get(run.id).await.err();
    assert!(is_corrupt(error, "unknown kind `saga`"));
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn an_epic_run_reads_back_as_an_epic() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let mut run = new_run("EP-1");
    run.item.kind = ItemKind::Epic;
    run.role = Role::Slicer;
    store.start(&run).await.unwrap();
    let row = store.get(run.id).await.unwrap().unwrap();
    assert_eq!((row.kind, row.role), (ItemKind::Epic, Role::Slicer));
    // `runs_of` is about stories only.
    assert_eq!(store.runs_of(PROJECT, "EP-1").await.unwrap(), vec![]);
    // Ending an unknown run is no error and ends nothing.
    let ended = store.end(RunId::new(), &end_completed()).await.unwrap();
    assert_eq!(ended, None);
    assert_eq!(store.open().await.unwrap().len(), 1);
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn events_and_calls_of_an_unknown_run_are_refused_or_empty() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1");
    store.start(&run).await.unwrap();
    let event = RunEvent::Image { id: "img".into() };
    let call = plain_call();
    assert_eq!(store.events(run.id).await.unwrap(), vec![]);
    assert_eq!(store.calls(run.id).await.unwrap(), vec![]);
    // No such run: the foreign key refuses.
    assert!(store.event(RunId::new(), 1, &event).await.is_err());
    assert!(store.call(RunId::new(), &call).await.is_err());
    // A seq used twice is refused.
    store.event(run.id, 1, &event).await.unwrap();
    assert!(store.event(run.id, 1, &event).await.is_err());
    store.call(run.id, &call).await.unwrap();
    assert!(store.call(run.id, &call).await.is_err());
    // Starting a run id twice is refused.
    assert!(store.start(&run).await.is_err());
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn a_failing_database_is_a_database_error_for_runs_and_seen_items() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let seen = SeenStore::new(db.pool().clone());
    let run = new_run("ED-1");
    exec(
        &db,
        "drop table story_prs, decider_calls, run_events, seen_items, runs",
    )
    .await
    .unwrap();
    let id = RunId::new();
    let event = RunEvent::Image { id: "i".into() };
    let errors = [
        store.start(&run).await.err(),
        store.end(id, &end_completed()).await.err(),
        store.get(id).await.err(),
        store.runs_of(PROJECT, "ED-1").await.err(),
        store.open().await.err(),
        store.event(id, 1, &event).await.err(),
        store.events(id).await.err(),
        store.call(id, &plain_call()).await.err(),
        store.calls(id).await.err(),
        store.pr("o/n", 1, &story("ED-1"), id).await.err(),
        store.pr_for("o/n", 1).await.err(),
        store.pr_state("o/n", 1, PrState::Open).await.err(),
        seen.get(PROJECT, "k").await.err(),
        seen.set(PROJECT, "k", "h").await.err(),
    ];
    for error in errors {
        assert!(matches!(error, Some(loom_store::StoreError::Database(_))));
    }
    db.drop_db().await.unwrap();
}

fn epic_run(key: &str) -> NewRun {
    let mut run = new_run(key);
    run.item.kind = ItemKind::Epic;
    run.role = Role::Slicer;
    run
}

#[tokio::test]
async fn epic_runs_of_returns_only_runs_since_the_last_move_to_intake() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let state = StateStore::new(db.pool().clone());
    let before = epic_run("EP-1");
    store.start(&before).await.unwrap();
    // A story with the same key text is another item.
    store.start(&new_run("EP-1")).await.unwrap();
    assert_eq!(store.epic_runs_of(PROJECT, "EP-1").await.unwrap().len(), 1);
    state
        .apply(&MoveRequest {
            item: ItemRef {
                kind: ItemKind::Epic,
                ..story("EP-1")
            },
            to: Target::Epic(loom_core::state::EpicState::Intake),
            actor: Actor::Loom,
            cause: Cause::Scripted { note: "t".into() },
            idempotency_key: "i1".into(),
        })
        .await
        .unwrap();
    let after = epic_run("EP-1");
    store.start(&after).await.unwrap();
    let runs = store.epic_runs_of(PROJECT, "EP-1").await.unwrap();
    assert_eq!(
        runs.iter().map(|r| r.id).collect::<Vec<_>>(),
        vec![after.id]
    );
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn prs_of_lists_an_items_pull_requests_by_kind_oldest_run_first() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let first = epic_run("EP-1");
    let second = epic_run("EP-1");
    let story_run = new_run("EP-1");
    for run in [&first, &second, &story_run] {
        store.start(run).await.unwrap();
    }
    let epic = ItemRef {
        kind: ItemKind::Epic,
        ..story("EP-1")
    };
    store.pr("o/plan", 9, &epic, second.id).await.unwrap();
    store.pr("o/plan", 4, &epic, first.id).await.unwrap();
    store
        .pr("o/code", 2, &story("EP-1"), story_run.id)
        .await
        .unwrap();
    store.pr_state("o/plan", 4, PrState::Closed).await.unwrap();
    let prs = store.prs_of(PROJECT, ItemKind::Epic, "EP-1").await.unwrap();
    assert_eq!(
        prs.iter().map(|p| (p.number, p.state)).collect::<Vec<_>>(),
        vec![(4, PrState::Closed), (9, PrState::Open)]
    );
    let prs = store
        .prs_of(PROJECT, ItemKind::Story, "EP-1")
        .await
        .unwrap();
    assert_eq!(prs.iter().map(|p| p.number).collect::<Vec<_>>(), vec![2]);
    let none = store
        .prs_of(PROJECT, ItemKind::Story, "nope")
        .await
        .unwrap();
    assert_eq!(none.len(), 0);
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn the_latest_rate_limit_is_the_last_run_that_ended_on_one() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    assert_eq!(store.latest_rate_limit().await.unwrap(), None);
    let end = |stop_cause| RunEnd {
        stop_cause,
        verdict: None,
        cli_version: None,
        image_id: None,
        head_commit: None,
        worked: true,
    };
    let first = new_run("ED-1");
    store.start(&first).await.unwrap();
    let ended = store
        .end(
            first.id,
            &end(StopCause::RateLimited { resets_at: Some(9) }),
        )
        .await
        .unwrap()
        .unwrap();
    // A later run that ended otherwise does not hide it.
    let other = new_run("ED-2");
    store.start(&other).await.unwrap();
    store
        .end(other.id, &end(StopCause::Completed))
        .await
        .unwrap();
    let limit = store.latest_rate_limit().await.unwrap().unwrap();
    assert_eq!((limit.ended_at, limit.resets_at), (ended, Some(9)));
    let second = new_run("ED-3");
    store.start(&second).await.unwrap();
    store
        .end(second.id, &end(StopCause::RateLimited { resets_at: None }))
        .await
        .unwrap();
    let limit = store.latest_rate_limit().await.unwrap().unwrap();
    assert_eq!(limit.resets_at, None);
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn auth_failed_since_sees_only_runs_that_ended_so_after_the_time() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1");
    store.start(&run).await.unwrap();
    let end = |stop_cause| RunEnd {
        stop_cause,
        verdict: None,
        cli_version: None,
        image_id: None,
        head_commit: None,
        worked: true,
    };
    assert!(!store.auth_failed_since(at(0)).await.unwrap());
    store
        .end(run.id, &end(StopCause::RateLimited { resets_at: None }))
        .await
        .unwrap();
    assert!(!store.auth_failed_since(at(0)).await.unwrap());
    let ended = store
        .end(run.id, &end(StopCause::AuthFailed))
        .await
        .unwrap()
        .unwrap();
    let second = Duration::seconds(1);
    assert!(store.auth_failed_since(ended - second).await.unwrap());
    assert!(!store.auth_failed_since(ended + second).await.unwrap());
    // The end time is the database's, not the caller's.
    let (now,): (OffsetDateTime,) = sqlx::query_as("select now()")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert!(ended <= now);
    db.drop_db().await.unwrap();
}

// AC: TU-05.3
#[tokio::test]
async fn the_approvals_of_two_runs_of_one_story_stay_apart() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run_a = new_run("ED-1");
    let run_b = new_run("ED-1");
    store.start(&run_a).await.unwrap();
    store.start(&run_b).await.unwrap();
    let approval = |hash: &str| DeciderCall {
        document_sha256: Some(hash.into()),
        document: Some(hash.as_bytes().to_vec()),
        ..plain_call()
    };

    store.call(run_a.id, &approval("aa")).await.unwrap();
    store.call(run_b.id, &approval("bb")).await.unwrap();

    let a = store.calls(run_a.id).await.unwrap();
    let b = store.calls(run_b.id).await.unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].document_sha256.as_deref(), Some("aa"));
    assert_eq!(b.len(), 1);
    assert_eq!(b[0].document_sha256.as_deref(), Some("bb"));
    db.drop_db().await.unwrap();
}

async fn story_to(
    state: &StateStore,
    key: &str,
    to: StoryState,
) -> Result<(), loom_store::StoreError> {
    state
        .apply(&MoveRequest {
            item: story(key),
            to: Target::Story(to),
            actor: Actor::Loom,
            cause: Cause::Scripted { note: "t".into() },
            idempotency_key: format!("{key}-{to:?}"),
        })
        .await
        .map(|_| ())
}

async fn ended(store: &RunStore, run: &NewRun) -> Result<(), loom_store::StoreError> {
    store.start(run).await?;
    store.end(run.id, &end_completed()).await?;
    Ok(())
}

fn ids(rows: &[loom_store::runs::RunRow]) -> Vec<RunId> {
    rows.iter().map(|r| r.id).collect()
}

// AC: TU-05.4
#[tokio::test]
async fn unclosed_lists_the_ended_runs_of_items_that_still_wait_for_them() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let state = StateStore::new(db.pool().clone());

    // A refiner that ended while its story is refining: listed.
    let refiner = new_run("ED-1");
    queue(&state, "ED-1", "q-ED-1").await.unwrap();
    story_to(&state, "ED-1", StoryState::Refining)
        .await
        .unwrap();
    ended(&store, &refiner).await.unwrap();
    // An implementer whose story is implementing: listed.
    let implementer = new_run("ED-2");
    queue(&state, "ED-2", "q-ED-2").await.unwrap();
    story_to(&state, "ED-2", StoryState::Refining)
        .await
        .unwrap();
    story_to(&state, "ED-2", StoryState::Refined).await.unwrap();
    story_to(&state, "ED-2", StoryState::Implementing)
        .await
        .unwrap();
    ended(&store, &implementer).await.unwrap();
    // A slicer whose epic is slicing: listed.
    let slicer = epic_run("EP-1");
    let epic = ItemRef {
        kind: ItemKind::Epic,
        ..story("EP-1")
    };
    for (to, idem) in [
        (loom_core::state::EpicState::Intake, "e1"),
        (loom_core::state::EpicState::Slicing, "e2"),
    ] {
        state
            .apply(&MoveRequest {
                item: epic.clone(),
                to: Target::Epic(to),
                actor: Actor::Loom,
                cause: Cause::Scripted { note: "t".into() },
                idempotency_key: idem.into(),
            })
            .await
            .unwrap();
    }
    ended(&store, &slicer).await.unwrap();

    // The story moved on (in review): left out.
    let moved_on = new_run("ED-3");
    queue(&state, "ED-3", "q-ED-3").await.unwrap();
    story_to(&state, "ED-3", StoryState::Refining)
        .await
        .unwrap();
    story_to(&state, "ED-3", StoryState::Refined).await.unwrap();
    story_to(&state, "ED-3", StoryState::Implementing)
        .await
        .unwrap();
    ended(&store, &moved_on).await.unwrap();
    story_to(&state, "ED-3", StoryState::InReview)
        .await
        .unwrap();
    // Closed: left out.
    let closed = new_run("ED-4");
    queue(&state, "ED-4", "q-ED-4").await.unwrap();
    story_to(&state, "ED-4", StoryState::Refining)
        .await
        .unwrap();
    ended(&store, &closed).await.unwrap();
    store.close(closed.id).await.unwrap();
    // Still open (not ended): left out.
    let open = new_run("ED-5");
    queue(&state, "ED-5", "q-ED-5").await.unwrap();
    story_to(&state, "ED-5", StoryState::Refining)
        .await
        .unwrap();
    store.start(&open).await.unwrap();
    // An earlier run of an item that a later run followed: only the latest counts.
    let older = new_run("ED-6");
    queue(&state, "ED-6", "q-ED-6").await.unwrap();
    story_to(&state, "ED-6", StoryState::Refining)
        .await
        .unwrap();
    ended(&store, &older).await.unwrap();
    let newer = new_run("ED-6");
    store.start(&newer).await.unwrap();
    // A queued story has no work waiting: left out.
    let queued = new_run("ED-7");
    queue(&state, "ED-7", "q-ED-7").await.unwrap();
    ended(&store, &queued).await.unwrap();
    // The same key of another kind does not confuse the state.
    let stray = epic_run("ED-1");
    ended(&store, &stray).await.unwrap();

    let got = store.unclosed().await.unwrap();
    assert_eq!(ids(&got), vec![refiner.id, implementer.id, slicer.id]);
    // Every other one that ended and is not closed.
    let over = store.given_up().await.unwrap();
    assert_eq!(ids(&over), vec![moved_on.id, older.id, queued.id, stray.id]);
    store.close(refiner.id).await.unwrap();
    assert_eq!(
        ids(&store.unclosed().await.unwrap()),
        vec![implementer.id, slicer.id]
    );
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn the_stages_after_the_end_are_recorded_and_read_back() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1");
    store.start(&run).await.unwrap();
    let fresh = store.get(run.id).await.unwrap().unwrap();
    assert_eq!(
        (
            fresh.captured_at,
            fresh.closed_at,
            fresh.build_log,
            fresh.worked
        ),
        (None, None, None, None)
    );

    let stop_cause = StopCause::Loom {
        fault: loom_core::fault::Fault::new(loom_core::fault::Place::Host, "podman is away"),
        worked: true,
    };
    store
        .end(
            run.id,
            &RunEnd {
                stop_cause,
                ..end_completed()
            },
        )
        .await
        .unwrap();
    let log = serde_json::json!([{"task": 1}, {"task": 2}]);
    store.captured(run.id, "abc123", "d1", &log).await.unwrap();
    let row = store.get(run.id).await.unwrap().unwrap();
    assert!(row.captured_at.is_some() && row.closed_at.is_none());
    assert_eq!(row.head_commit.as_deref(), Some("abc123"));
    assert_eq!(row.build_log, Some(log));
    assert_eq!(row.bundle_sha256.as_deref(), Some("d1"));
    assert_eq!(row.worked, Some(true));

    store.close(run.id).await.unwrap();
    let first = store.get(run.id).await.unwrap().unwrap().closed_at;
    assert!(first.is_some());
    store.close(run.id).await.unwrap();
    assert_eq!(store.get(run.id).await.unwrap().unwrap().closed_at, first);
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn whether_the_worker_had_begun_is_stored_for_every_end() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    for (key, stop_cause) in [
        ("ED-1", StopCause::Completed),
        ("ED-2", StopCause::Cancelled),
        ("ED-3", StopCause::AuthFailed),
    ] {
        for worked in [true, false] {
            let run = new_run(key);
            store.start(&run).await.unwrap();
            assert_eq!(store.get(run.id).await.unwrap().unwrap().worked, None);
            let end = RunEnd {
                stop_cause: stop_cause.clone(),
                worked,
                ..end_completed()
            };
            store.end(run.id, &end).await.unwrap();
            let row = store.get(run.id).await.unwrap().unwrap();
            assert_eq!(row.worked, Some(worked), "{stop_cause:?}");
        }
    }
    db.drop_db().await.unwrap();
}

// A stage that is written nowhere would be lost in silence.
// AC: TU-05.4
#[tokio::test]
async fn a_stage_of_a_run_without_a_record_is_an_error() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = RunId::new();
    let none = serde_json::json!([]);
    for said in [
        store.captured(run, "abc", "d1", &none).await,
        store
            .capture_failed(run, &StopCause::Completed, &none)
            .await,
        store.close(run).await,
        store.set_verdict(run, &none).await,
        store.interrupt(run).await,
    ] {
        assert!(
            matches!(&said, Err(loom_store::StoreError::NoSuchRun { run: of }) if *of == run),
            "{said:?}"
        );
    }
    db.drop_db().await.unwrap();
}

// Its data goes with it, and its worker may still write there.
// AC: TU-05.4
#[tokio::test]
async fn a_run_that_has_not_ended_is_not_closed() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1");
    store.start(&run).await.unwrap();
    let none = serde_json::json!([]);

    for said in [
        store.close(run.id).await,
        store
            .capture_failed(run.id, &StopCause::Completed, &none)
            .await,
    ] {
        let why = said.expect_err("it runs");
        assert!(why.to_string().contains("has not ended"), "{why}");
    }

    let row = store.get(run.id).await.unwrap().unwrap();
    assert!(row.closed_at.is_none() && row.stop_cause.is_none());
    db.drop_db().await.unwrap();
}

// The verdict that names the capture and the end of the run are one write: a crash cannot leave a
// run that passed for its item and has no data.
// AC: TU-05.4
#[tokio::test]
async fn a_run_whose_capture_failed_is_closed_with_its_cause_and_its_verdict() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1");
    ended(&store, &run).await.unwrap();
    let before = store.get(run.id).await.unwrap().unwrap();
    let cause = StopCause::Failed { exit_code: None };
    let verdict = serde_json::json!({"failures": [{"check": "capture", "what": "capture: no"}]});

    store
        .capture_failed(run.id, &cause, &verdict)
        .await
        .unwrap();

    let row = store.get(run.id).await.unwrap().unwrap();
    assert_eq!(row.stop_cause, Some(cause));
    assert_eq!(row.verdict, Some(verdict));
    assert!(row.closed_at.is_some() && row.captured_at.is_none());
    assert_eq!(row.ended_at, before.ended_at, "its end stays");
    db.drop_db().await.unwrap();
}

// AC: TU-05.4
#[tokio::test]
async fn every_ended_run_but_the_kept_ones_is_closed() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let (kept, other, open) = (new_run("ED-1"), new_run("ED-2"), new_run("ED-3"));
    ended(&store, &kept).await.unwrap();
    ended(&store, &other).await.unwrap();
    store.start(&open).await.unwrap();

    store
        .close_all_but(&std::collections::HashSet::from([kept.id]))
        .await
        .unwrap();

    for (run, closed) in [(&kept, false), (&other, true), (&open, false)] {
        let row = store.get(run.id).await.unwrap().unwrap();
        assert_eq!(row.closed_at.is_some(), closed, "{}", row.key);
    }
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn a_call_the_decider_could_not_answer_reads_back_as_unanswered() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let run = new_run("ED-1");
    store.start(&run).await.unwrap();
    store.call(run.id, &plain_call()).await.unwrap();
    let unanswered = DeciderCall {
        seq: 2,
        unanswered: true,
        ..plain_call()
    };
    store.call(run.id, &unanswered).await.unwrap();
    let calls = store.calls(run.id).await.unwrap();
    assert_eq!(
        calls.iter().map(|c| c.unanswered).collect::<Vec<_>>(),
        [false, true]
    );
    db.drop_db().await.unwrap();
}

// Whoever finds the record may be late: the run's own end, stored a moment before, stays as it is.
// AC: TU-05.4
#[tokio::test]
async fn only_a_run_without_an_end_is_cut_off_and_reads_as_interrupted() {
    let db = TestDb::create().await.unwrap();
    let store = RunStore::new(db.pool().clone());
    let (left, done) = (new_run("ED-1"), new_run("ED-2"));
    store.start(&left).await.unwrap();
    ended(&store, &done).await.unwrap();
    let before = store.get(done.id).await.unwrap();

    assert!(store.cut_off(left.id).await.unwrap());
    assert!(!store.cut_off(left.id).await.unwrap(), "it has ended now");
    assert!(!store.cut_off(done.id).await.unwrap());
    assert!(!store.cut_off(RunId::new()).await.unwrap());

    let row = store.get(left.id).await.unwrap().unwrap();
    assert!(row.ended_at.is_some() && row.interrupted_at.is_some());
    // Nobody knows whether its worker had begun, so it counts as if it had.
    assert_eq!(
        (row.stop_cause, row.worked, row.closed_at),
        (Some(StopCause::Cancelled), Some(true), None)
    );
    assert_eq!(store.get(done.id).await.unwrap(), before);
    db.drop_db().await.unwrap();
}
