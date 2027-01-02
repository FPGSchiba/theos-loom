//! What becomes of a hold when somebody writes it meanwhile, when the database refuses a write, and while
//! the server stops (spec P05 §11.3). Part of the `steps` test binary (included from `steps.rs`).

use std::fs;
use std::sync::Arc;

use loom::reconciler::{PollSource, Reconciler, no_sweep};
use loom::step::StepDeps;
use loom_core::fault::{Fault, Place};
use loom_core::reconcile::Step;
use loom_core::reconcile::holds::{Hold, StepKind};
use loom_core::run::StopCause;
use loom_core::state::{StoryState, Target};
use loom_store::StoreError;
use loom_store::holds::{HoldStore, NextTry};
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::edges::refuse_pushes;
use crate::faults::{moved, own};
use crate::holds::{
    ONLY_THE_BACKLOG_STORY, ONLY_THE_STORY, PATIENCE, all_runs, cut_off_three_runs, limited,
    only_hold, refuse, story, until_held, until_state,
};
use crate::holds_end::hold_due;
use crate::loop_world::Loop;
use crate::reconciler::{Gate, epic_left_alone, eventually, reconciler};
use crate::sandbox::{BACKLOG, Sandbox};
use crate::world::Res;

/// A reset far away.
const RESET: i64 = 4_000_000_000;

/// The world, its gate, and the reconciler over both.
fn gated(l: &Loop) -> (Arc<Gate>, Arc<Reconciler>) {
    let gate = Gate::over(Arc::clone(&l.deps.driver));
    let deps = StepDeps {
        driver: gate.clone(),
        ..l.deps.clone()
    };
    let rec = reconciler(l, deps, no_sweep());
    (gate, rec)
}

/// Waits until `n` writers wait for a row of the holds.
async fn writers_wait(l: &Loop, n: i64) -> Res<()> {
    eventually("a write to wait", || async {
        let (waiting,): (i64,) = sqlx::query_as(
            "select count(*) from pg_stat_activity \
             where datname = current_database() and wait_event_type = 'Lock'",
        )
        .fetch_one(l.rig.db.pool())
        .await?;
        Ok(waiting == n)
    })
    .await
}

/// Writes `fault` at the moment between the read and the write of `reader`: the row is locked while
/// `reader` reads it, the fault is the first to get it, and `reader`'s own write comes after that.
async fn in_between<T: Send + 'static>(
    l: &Loop,
    (fault, kind, next): (Fault, StepKind, NextTry),
    reader: impl AsyncFnOnce() -> Res<JoinHandle<T>>,
) -> Res<T> {
    let mut lock = l.rig.db.pool().begin().await?;
    sqlx::query("select id from holds where ended_at is null for update")
        .execute(&mut *lock)
        .await?;
    let store: HoldStore = l.hold_store();
    let now = store.now().await?;
    let write: JoinHandle<Result<(), StoreError>> =
        tokio::spawn(async move { store.hold(&fault, kind, next, now).await.map(drop) });
    writers_wait(l, 1).await?;
    let reading = reader().await?;
    writers_wait(l, 2).await?;
    lock.commit().await?;
    write.await??;
    Ok(tokio::time::timeout(PATIENCE, reading).await??)
}

/// The account's limit, whose reset somebody has learned.
fn known_reset() -> (Fault, StepKind, NextTry) {
    let limit = Fault::new(Place::Claude, "the limit, with its reset");
    (limit, StepKind::Start, NextTry::At(RESET))
}

// AC: TU-05.4
#[tokio::test]
async fn a_hold_that_changed_since_the_pass_read_it_is_not_tried_and_keeps_its_wait() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    hold_due(&l, &[Place::Claude], StepKind::Start).await?;
    let (_gate, rec) = gated(&l);

    let steps = in_between(&l, known_reset(), async || {
        let rec = Arc::clone(&rec);
        Ok(tokio::spawn(
            async move { rec.pass(PollSource::Last).await },
        ))
    })
    .await??;

    assert!(
        !steps.iter().any(|s| matches!(s, Step::StartRun { .. })),
        "{steps:?}"
    );
    assert_eq!(only_hold(&l).await?.next_try, Some(RESET));
    rec.idle().await;
    l.finish().await
}

// Nobody needed the place when the pass read the hold. Somebody has failed there since.
// AC: TU-05.4
#[tokio::test]
async fn a_hold_that_is_over_stays_when_it_changed_since_the_pass_read_it() -> Res<()> {
    let l = Loop::new().await?;
    epic_left_alone(&l).await?;
    hold_due(&l, &[Place::Claude], StepKind::Start).await?;
    let (_gate, rec) = gated(&l);

    in_between(&l, known_reset(), async || {
        let rec = Arc::clone(&rec);
        Ok(tokio::spawn(
            async move { rec.pass(PollSource::Last).await },
        ))
    })
    .await??;

    assert_eq!(only_hold(&l).await?.next_try, Some(RESET));
    rec.idle().await;
    l.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_poll_s_hold_that_changed_since_it_was_read_is_not_tried() -> Res<()> {
    let l = Loop::new().await?;
    hold_due(&l, &[Place::Host], StepKind::Poll).await?;
    let (_gate, rec) = gated(&l);
    let before = l.deps.poller.latest().ok_or("no poll")?;
    l.commit_to_planning(&[("note.md", "a new head")])?;
    let token = Fault::new(Place::Host, "the token is not set");

    in_between(
        &l,
        (token, StepKind::Poll, NextTry::At(RESET)),
        async || {
            let rec = Arc::clone(&rec);
            Ok(tokio::spawn(
                async move { rec.pass(PollSource::Fresh).await },
            ))
        },
    )
    .await??;

    let hold = only_hold(&l).await?;
    assert_eq!((hold.next_try, hold.tries), (Some(RESET), 1));
    let latest = l.deps.poller.latest().ok_or("no poll")?;
    assert_eq!(latest.head, before.head, "it went on from the last poll");
    rec.idle().await;
    l.finish().await
}

/// The CLI's lines when the plan's limit is reached before the model said a word.
fn limited_at_once() -> Value {
    json!({"first_lines": [{"type": "rate_limit_event", "rate_limit_info": {
        "status": "rejected", "rateLimitType": "five_hour", "resetsAt": null
    }}]})
}

// The try of the account's hold fails as well, and does not know the reset: a gap never shortens it.
// AC: TU-05.4
#[tokio::test]
async fn a_known_reset_that_is_written_while_a_try_fails_outlasts_the_try_s_gap() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    l.rig.script(&limited_at_once())?;
    hold_due(&l, &[Place::Claude], StepKind::Start).await?;
    let (gate, rec) = gated(&l);
    rec.pass(PollSource::Last).await?;
    tokio::time::timeout(PATIENCE, gate.entered.notified()).await?;

    in_between(&l, known_reset(), async || {
        gate.release.add_permits(1);
        let rec = Arc::clone(&rec);
        Ok(tokio::spawn(async move { rec.idle().await }))
    })
    .await?;

    let hold = only_hold(&l).await?;
    assert_eq!(hold.next_try, Some(RESET));
    assert_eq!(hold.what, "the limit, with its reset");
    assert_eq!(hold.tries, 2, "the try failed all the same");
    // It is still a known reset: a restart does not make it due.
    l.hold_store().after_restart(1).await?;
    assert_eq!(only_hold(&l).await?.next_try, Some(RESET));
    l.finish().await
}

// The finish failed and the database was away for its hold: nothing is counted and nothing else starts
// for it; the next pass asks again and writes it.
// AC: TU-05.4
#[tokio::test]
async fn a_hold_that_cannot_be_written_is_written_by_the_next_pass() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?.with_gaps(1);
    refuse_pushes(&sb.component)?;
    sb.drive_until("the refiner judged", async |s| {
        let runs = s.l.runs(&story()).await?;
        Ok(runs.iter().any(|r| r.verdict.is_some()))
    })
    .await?;
    refuse(&sb.l, 1, "holds", "insert or update").await?;

    sb.drive(1).await?;
    assert_eq!(sb.l.holds().await?, []);
    sb.drive(1).await?;

    let hold = only_hold(&sb.l).await?;
    assert_eq!((hold.place, hold.tries), (own(&story()), 1));
    assert_eq!(all_runs(&sb.l).await?.len(), 1);
    sb.finish().await
}

// The worker has started and the host's hold cannot be ended then: it ends at the next moment that the
// run tells of.
// AC: TU-05.4
#[tokio::test]
async fn a_hold_that_cannot_be_ended_is_ended_a_moment_later() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    hold_due(&l, &[Place::Host], StepKind::Start).await?;
    refuse(&l, 1, "holds", "update of ended_at").await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());

    rec.pass(PollSource::Last).await?;
    rec.idle().await;

    assert_eq!(l.holds().await?, []);
    let (asked,): (i64,) = sqlx::query_as("select last_value from refusals")
        .fetch_one(l.rig.db.pool())
        .await?;
    assert_eq!(asked, 2);
    l.finish().await
}

/// What a pass writes before its steps: an end, an item's rest, a list of the items held back.
async fn refused_pass(l: &Loop, rec: &Reconciler, on: &str) -> Res<()> {
    refuse(l, 1, "holds", on).await?;
    let refused = rec.pass(PollSource::Last).await;
    assert!(refused.is_err(), "{on}: {refused:?}");
    rec.idle().await;
    assert_eq!(all_runs(l).await?, [], "{on}");
    // The database takes it now: the next pass writes it and goes on.
    rec.pass(PollSource::Last).await?;
    rec.idle().await;
    Ok(())
}

// AC: TU-05.4
#[tokio::test]
async fn no_step_starts_before_what_the_pass_decided_about_the_holds_is_written() -> Res<()> {
    // Nobody settles anything, so that hold is over; the story itself may start.
    let l = Loop::new().await?;
    l.queued().await?;
    let nobody = Place::Repository {
        repo: "o/other".into(),
    };
    hold_due(&l, &[nobody], StepKind::Settle).await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());
    refused_pass(&l, &rec, "update of ended_at").await?;
    assert_eq!(all_runs(&l).await?.len(), 1);
    assert_eq!(l.holds().await?, []);
    l.finish().await?;

    // The story is held back, and the epic's step could start.
    let l = Loop::new().await?;
    l.queued().await?;
    let fault = Fault::new(Place::Host, "no image");
    let store = l.hold_store();
    store
        .fail(&fault, StepKind::Start, NextTry::At(RESET), 1)
        .await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());
    refused_pass(&l, &rec, "update of holds_back").await?;
    assert_eq!(only_hold(&l).await?.holds_back, [l.story().key]);
    l.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn no_step_starts_before_an_item_s_rest_is_written() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BACKLOG_STORY).await?.with_gaps(1);
    let item = Sandbox::story(BACKLOG, None);
    cut_off_three_runs(&sb.l, &item).await?;
    sb.l.deps.poller.poll().await?;
    refuse(&sb.l, 1, "holds", "insert").await?;

    let refused = sb.rec.pass(PollSource::Last).await;

    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(sb.l.holds().await?, []);
    sb.drive(1).await?;
    let rest: Hold = only_hold(&sb.l).await?;
    assert_eq!((rest.place, rest.kind), (own(&item), StepKind::Start));
    assert_eq!(all_runs(&sb.l).await?.len(), 3);
    sb.finish().await
}

/// Runs the loop until the story's run is about to start, cancels it, and lets the run go on in the
/// grace.
async fn ends_in_the_grace(l: &Loop) -> Res<()> {
    let (gate, rec) = gated(l);
    let cancel = CancellationToken::new();
    let running = tokio::spawn({
        let (rec, cancel) = (Arc::clone(&rec), cancel.clone());
        async move { rec.run(cancel).await }
    });
    tokio::time::timeout(PATIENCE, gate.entered.notified()).await?;
    cancel.cancel();
    gate.release.add_permits(10);
    tokio::time::timeout(PATIENCE, running).await???;
    Ok(())
}

// What a run learned of the account is as true after the restart: the next one must not pay to find out.
// AC: TU-05.4
#[tokio::test]
async fn a_rate_limit_that_ends_a_run_during_the_shutdown_is_held() -> Res<()> {
    for reset in [Some(RESET), None] {
        let l = Loop::new().await?;
        epic_left_alone(&l).await?;
        l.seed(&l.story(), &[Target::Story(StoryState::Queued)])
            .await?;
        l.rig.script(&limited(reset))?;

        ends_in_the_grace(&l).await?;

        let hold = only_hold(&l).await?;
        assert_eq!((hold.place, hold.kind), (Place::Claude, StepKind::Start));
        if reset.is_some() {
            assert_eq!(hold.next_try, reset);
        }
        l.finish().await?;
    }
    Ok(())
}

// The shutdown takes containers away: a run that the host lost then says nothing of the host.
// AC: TU-05.4
#[tokio::test]
async fn a_run_that_the_host_loses_during_the_shutdown_writes_no_hold() -> Res<()> {
    let l = Loop::new().await?;
    epic_left_alone(&l).await?;
    l.seed(&l.story(), &[Target::Story(StoryState::Queued)])
        .await?;
    l.launcher_is_down(true)?;

    ends_in_the_grace(&l).await?;

    let runs = l.runs(&l.story()).await?;
    assert!(
        matches!(&runs[0].stop_cause, Some(StopCause::Loom { fault, .. }) if fault.place == Place::Host),
        "{:?}",
        runs[0].stop_cause
    );
    assert_eq!(l.hold_history().await?, []);
    l.finish().await
}

// The run worked in the repository that the component had then. A hold on that one would stop no step, so
// the story itself waits, and says why.
// AC: TU-05.4
#[tokio::test]
async fn a_finish_in_a_repository_the_component_left_waits_as_its_item() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?.with_gaps(1);
    sb.drive_until("the refiner judged", async |s| {
        let runs = s.l.runs(&story()).await?;
        Ok(runs.iter().any(|r| r.verdict.is_some()))
    })
    .await?;
    let review = sb.component.with_file_name("review.git");
    sb.jann_edits("components/sandbox/component.toml", |text| {
        let (from, to) = (sb.component.display().to_string(), review.display());
        text.replace(&from, &to.to_string())
    })?;
    let gone = moved(&sb.component)?;

    let hold = until_held(&sb).await?;

    assert_eq!((hold.place, hold.kind), (own(&story()), StepKind::Finish));
    assert!(
        hold.what.starts_with("repository sandbox/component: "),
        "{}",
        hold.what
    );
    fs::rename(gone, &sb.component)?;
    sb.l.gaps_pass().await?;
    until_state(&sb, &story(), "refined").await?;
    assert_eq!(sb.l.holds().await?, []);
    sb.finish().await
}

// The loop outlives a pass that the database fails: the next one decides again.
// AC: TU-05.4
#[tokio::test]
async fn a_pass_that_fails_does_not_end_the_loop() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    hold_due(&l, &[Place::Host], StepKind::Start).await?;
    refuse(&l, 1, "holds", "update").await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());
    let cancel = CancellationToken::new();
    // Its first pass fails: it cannot write the try. The timer is an hour away.
    let running = tokio::spawn({
        let (rec, cancel) = (Arc::clone(&rec), cancel.clone());
        async move { rec.run(cancel).await }
    });

    eventually("a run after a pass that failed", || async {
        rec.trigger();
        Ok(!l.runs(&l.story()).await?.is_empty())
    })
    .await?;

    let (asked,): (i64,) = sqlx::query_as("select last_value from refusals")
        .fetch_one(l.rig.db.pool())
        .await?;
    assert!(asked > 1, "a pass was refused and another one went on");
    cancel.cancel();
    tokio::time::timeout(PATIENCE, running).await???;
    l.finish().await
}
