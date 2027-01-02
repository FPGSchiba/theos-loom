//! The reconciler loop (spec R-c, R-d, R-e): passes, single flight, recovery after a restart, the
//! `AuthFailed` stop and the shutdown. Part of the `steps` test binary (included from `steps.rs`),
//! because it runs on the steps' world: the driver with the scripted fake `claude`, the fake `gh`,
//! the stand-in decider and a throwaway PostgreSQL.
//!
//! Passes are driven by hand (`Reconciler::pass`, `idle`) so that nothing here waits for a timer;
//! only the test of the running loop watches the database until the loop has done its work.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use loom::driver::{DriverError, RunPlan, RunResult, StartHook};
use loom::reconciler::{
    PollSource, Reconciler, ReconcilerConfig, ReconcilerError, Sweep, no_sweep, workspace_sweep,
};
use loom::step::{RunDriver, StepDeps};
use loom_core::decider::BoxFuture;
use loom_core::kit::{BRIEF_FORMAT, Brief, PLAN_ROOT, Role};
use loom_core::reconcile::Step;
use loom_core::run::{RunId, StopCause};
use loom_core::state::{Cause, EpicState, ItemRef, StoryState, Target};
use loom_run::config::RunConfig;
use loom_store::runs::{NewRun, RunEnd, RunInputs};
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::Custom;
use crate::loop_world::Loop;
use crate::world::{Res, STORY};

/// A run driver that holds every run at its start until the test lets it go.
struct Gate {
    inner: Arc<dyn RunDriver>,
    calls: AtomicUsize,
    entered: Notify,
    release: Semaphore,
}

impl Gate {
    fn over(inner: Arc<dyn RunDriver>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            calls: AtomicUsize::new(0),
            entered: Notify::new(),
            release: Semaphore::new(0),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl RunDriver for Gate {
    fn run(
        &self,
        plan: RunPlan,
        started: Option<StartHook>,
    ) -> BoxFuture<'_, Result<RunResult, DriverError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.entered.notify_one();
            if let Ok(permit) = self.release.acquire().await {
                permit.forget();
            }
            self.inner.run(plan, started).await
        })
    }

    fn inspection<'a>(
        &'a self,
        slug: &'a str,
    ) -> BoxFuture<'a, Result<loom::inspect::InspectRepo, loom::inspect::InspectError>> {
        self.inner.inspection(slug)
    }

    fn captured(&self, run: RunId) -> Option<loom::driver::Captured> {
        self.inner.captured(run)
    }

    fn discard(&self, run: RunId) -> BoxFuture<'_, ()> {
        self.inner.discard(run)
    }

    /// A held run goes on into the driver, which cancels it.
    fn stop(&self) {
        self.inner.stop();
        self.release.add_permits(1);
    }
}

/// The loop's configuration: the timer never fires within a test.
fn config(shutdown_grace: Duration) -> ReconcilerConfig {
    ReconcilerConfig {
        poll_interval: Duration::from_secs(3600),
        max_runs: 4,
        shutdown_grace,
        finish_patience: Duration::from_hours(1),
    }
}

async fn reconciler(l: &Loop, deps: StepDeps, sweep: Sweep) -> Res<Arc<Reconciler>> {
    let rec = Reconciler::new(
        deps,
        l.rig.db.pool(),
        config(Duration::from_secs(120)),
        sweep,
    )
    .await?;
    Ok(Arc::new(rec))
}

/// Whether `steps` start a run of the story with `role` and `attempt`.
fn starts(steps: &[Step], role: Role, attempt: u8) -> bool {
    steps.iter().any(|s| {
        matches!(s, Step::StartRun { item, role: r, attempt: a }
            if item.key == STORY && *r == role && *a == attempt)
    })
}

/// How many steps of `steps` start a run of any item.
fn run_starts(steps: &[Step]) -> usize {
    steps
        .iter()
        .filter(|s| matches!(s, Step::StartRun { .. } | Step::Retry { .. }))
        .count()
}

fn new_run(item: &ItemRef, role: Role, attempt: u8) -> NewRun {
    let id = RunId::new();
    NewRun {
        id,
        item: item.clone(),
        role,
        attempt,
        kit_ref: "main".into(),
        kit_version: "1.0.0".into(),
        branch: format!("story/{}", item.key),
        base_commit: "base".into(),
        inputs: RunInputs {
            prompt: "a test".into(),
            brief: Brief {
                format: BRIEF_FORMAT,
                role,
                run_id: id,
                story_runs: vec![id],
                plan_root: PLAN_ROOT.into(),
                story: None,
                design_path: None,
                plan_path: None,
                output_dir: None,
                epic: None,
                decider_tool: "mcp__loom__ask_decider".into(),
            },
            mounts: Vec::new(),
            plan_files: Vec::new(),
        },
    }
}

/// A refiner run that a crash left open: the story is `refining`, the record has no end.
async fn crashed_refiner(l: &Loop) -> Res<RunId> {
    l.queued().await?;
    l.seed(&l.story(), &[Target::Story(StoryState::Refining)])
        .await?;
    let run = new_run(&l.story(), Role::Refiner, 1);
    l.deps.stores.runs.start(&run).await?;
    Ok(run.id)
}

/// Leaves the epic blocked with its content seen: the loop does nothing for it and queues none of
/// its stories.
async fn epic_left_alone(l: &Loop) -> Res<()> {
    l.seed(
        &l.epic(),
        &[
            Target::Epic(EpicState::Intake),
            Target::Epic(EpicState::Active),
            Target::Epic(EpicState::Blocked),
        ],
    )
    .await?;
    let poll = l.deps.poller.poll().await?;
    let epic = poll
        .items
        .iter()
        .find(|p| p.item.key == l.epic().key)
        .ok_or("no epic")?;
    l.deps
        .stores
        .seen
        .set("shop", &epic.item.key, &epic.hash)
        .await?;
    Ok(())
}

/// Waits until `done` holds; the database is watched, never the clock trusted.
async fn eventually<F, Fut>(what: &str, mut done: F) -> Res<()>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Res<bool>>,
{
    for _ in 0..1200 {
        if done().await? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(format!("timed out waiting for {what}").into())
}

#[tokio::test]
async fn a_pass_starts_a_step_and_the_next_pass_on_the_last_poll_finishes_it() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep()).await?;

    let first = rec.pass(PollSource::Last).await?;
    rec.idle().await;

    // No poll was there yet, so the pass made one; the refiner ran to its end.
    assert!(starts(&first, Role::Refiner, 1), "{first:?}");
    let runs = l.runs(&l.story()).await?;
    assert_eq!(runs.len(), 1);
    assert!(runs[0].ended_at.is_some());
    // The run's end is what the next pass reads: Loom's work after it, then the next role.
    let second = rec.pass(PollSource::Last).await?;
    rec.idle().await;
    assert!(
        second.iter().any(|s| matches!(s, Step::Finish { .. })),
        "{second:?}"
    );
    assert_eq!(l.state(&l.story()).await?, "refined");
    let third = rec.pass(PollSource::Last).await?;
    rec.idle().await;
    assert!(starts(&third, Role::Implementer, 1), "{third:?}");
    l.finish().await
}

#[tokio::test]
async fn the_running_loop_goes_on_when_a_run_ends_without_waiting_for_the_timer() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep()).await?;
    let cancel = CancellationToken::new();
    let task = tokio::spawn({
        let (rec, cancel) = (Arc::clone(&rec), cancel.clone());
        async move { rec.run(cancel).await }
    });

    // The poll interval is an hour: the implementer can only start because the refiner's end,
    // then the end of its Finish, woke the loop.
    eventually("the implementer to start", || async {
        Ok(l.runs(&l.story()).await?.len() >= 2)
    })
    .await?;
    cancel.cancel();

    // Shutdown lets the run in progress end and returns cleanly.
    let ended = tokio::time::timeout(Duration::from_secs(120), task).await??;
    assert!(ended.is_ok(), "{ended:?}");
    let runs = l.runs(&l.story()).await?;
    assert_eq!(runs[1].role, Role::Implementer);
    assert!(runs[1].ended_at.is_some());
    l.finish().await
}

#[tokio::test]
async fn two_passes_at_once_start_a_story_s_run_once_and_a_later_pass_waits_for_it() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let gate = Gate::over(Arc::clone(&l.deps.driver));
    let rec = reconciler(
        &l,
        StepDeps {
            driver: gate.clone(),
            ..l.deps.clone()
        },
        no_sweep(),
    )
    .await?;

    // Two triggers at once.
    let (a, b) = tokio::join!(rec.pass(PollSource::Last), rec.pass(PollSource::Fresh));
    let (a, b) = (a?, b?);
    gate.entered.notified().await;

    // The story's run is held at its start; not one pass started a second step for the item.
    assert_eq!(gate.calls(), 1);
    assert_eq!(run_starts(&a) + run_starts(&b), 1, "{a:?} {b:?}");
    let again = rec.pass(PollSource::Last).await?;
    assert_eq!(run_starts(&again), 0, "{again:?}");
    assert_eq!(gate.calls(), 1);

    gate.release.add_permits(1);
    rec.idle().await;
    assert_eq!(l.runs(&l.story()).await?.len(), 1);
    assert_eq!(gate.calls(), 1);
    l.finish().await
}

// A finish that fails for a cause that stays must not leave its item working for ever.
// AC: TU-05.4
#[tokio::test]
async fn a_finish_that_keeps_failing_in_the_same_way_blocks_its_item_with_the_cause() -> Res<()> {
    let l = Loop::new().await?;
    epic_left_alone(&l).await?;
    l.seed(&l.story(), &[Target::Story(StoryState::Queued)])
        .await?;
    crate::edges::refuse_pushes(&l.rig.world.component)?;
    let rec = Reconciler::new(
        l.deps.clone(),
        l.rig.db.pool(),
        ReconcilerConfig {
            finish_patience: Duration::ZERO,
            ..config(Duration::from_secs(120))
        },
        no_sweep(),
    )
    .await?;

    // The run, the finish that fails, and the finish that fails with the same again.
    for state in ["refining", "refining", "blocked"] {
        rec.pass(PollSource::Fresh).await?;
        rec.idle().await;
        assert_eq!(l.state(&l.story()).await?, state);
    }

    let run = l.last_run(&l.story()).await?;
    let Cause::Blocked { note, .. } = l.cause(&l.story()).await? else {
        return Err("not blocked".into());
    };
    assert!(
        note.contains(&run.to_string()) && note.contains("refused"),
        "{note}"
    );
    assert!(l.deps.driver.captured(run).is_none());
    l.finish().await
}

#[tokio::test]
async fn a_step_in_progress_takes_one_place_and_leaves_the_others_to_other_stories() -> Res<()> {
    let l = Loop::new().await?;
    epic_left_alone(&l).await?;
    l.seed(&l.story(), &[Target::Story(StoryState::Queued)])
        .await?;
    let gate = Gate::over(Arc::clone(&l.deps.driver));
    let rec = Reconciler::new(
        StepDeps {
            driver: gate.clone(),
            ..l.deps.clone()
        },
        l.rig.db.pool(),
        ReconcilerConfig {
            max_runs: 2,
            ..config(Duration::from_secs(120))
        },
        no_sweep(),
    )
    .await?;
    // The story's run is held at its start, before its record; a second story is queued then.
    rec.pass(PollSource::Fresh).await?;
    gate.entered.notified().await;
    let second = ItemRef {
        key: "SH-3".into(),
        ..l.story()
    };
    l.seed(&second, &[Target::Story(StoryState::Queued)])
        .await?;

    let steps = rec.pass(PollSource::Last).await?;

    assert!(
        steps
            .iter()
            .any(|s| matches!(s, Step::StartRun { item, .. } if item.key == "SH-3")),
        "{steps:?}"
    );
    assert_eq!(run_starts(&steps), 1, "{steps:?}");
    gate.release.add_permits(2);
    rec.idle().await;
    l.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn after_a_restart_the_open_run_is_interrupted_and_the_step_starts_again_with_its_attempt()
-> Res<()> {
    let l = Loop::new().await?;
    let crashed = crashed_refiner(&l).await?;
    let data = l.rig.world.data.clone();
    fs::create_dir_all(data.join("runs/leftover"))?;
    fs::write(data.join("runs/leftover/file"), "a clone a crash left")?;
    fs::create_dir_all(data.join("captures/leftover"))?;
    // The sweep is the data directory's; it also tells how many records were open when it ran.
    let open_at_sweep = Arc::new(AtomicUsize::new(usize::MAX));
    let sweep: Sweep = {
        let config = RunConfig::from_toml(&format!(
            "data_dir = '{}'\nimage = 'i'\nproxy_image = 'p'\n",
            data.display()
        ))?;
        let inner = workspace_sweep(config);
        let (runs, seen) = (l.deps.stores.runs.clone(), Arc::clone(&open_at_sweep));
        Box::new(move |keep| {
            let (runs, seen, sweeping) = (runs.clone(), Arc::clone(&seen), inner(keep));
            Box::pin(async move {
                let open = runs.open().await.map_err(|e| e.to_string())?;
                seen.store(open.len(), Ordering::SeqCst);
                sweeping.await
            })
        })
    };
    // A restarted server: a new reconciler over the same database.
    let rec = reconciler(&l, l.deps.clone(), sweep).await?;

    rec.recover().await?;

    // The sweep ran first (the record was still open then); now the record is closed and marked.
    assert_eq!(open_at_sweep.load(Ordering::SeqCst), 1);
    assert!(!data.join("runs/leftover").exists());
    assert!(
        !data.join("captures").exists(),
        "the captures are swept too"
    );
    let row = l.deps.stores.runs.get(crashed).await?.ok_or("no run")?;
    assert!(row.ended_at.is_some());
    assert!(row.interrupted_at.is_some());
    assert_eq!(l.deps.stores.runs.open().await?.len(), 0);
    // The step starts again with the same attempt: the interrupted run used no retry.
    let steps = rec.pass(PollSource::Fresh).await?;
    rec.idle().await;
    assert!(starts(&steps, Role::Refiner, 1), "{steps:?}");
    assert!(!starts(&steps, Role::Refiner, 2), "{steps:?}");
    assert!(
        !steps.iter().any(|s| matches!(s, Step::Retry { .. })),
        "{steps:?}"
    );
    let runs = l.runs(&l.story()).await?;
    assert_eq!(runs.len(), 2);
    assert_eq!((runs[1].role, runs[1].attempt), (Role::Refiner, 1));
    l.finish().await
}

// A worker must not be able to keep the server from starting by what it left behind.
#[tokio::test]
async fn a_leftover_that_cannot_be_removed_does_not_stop_the_loop() -> Res<()> {
    let l = Loop::new().await?;
    let data = l.rig.world.data.clone();
    // Not a folder where one is expected: neither sweep can do anything with it.
    fs::create_dir_all(&data)?;
    fs::write(data.join("captures"), "x")?;
    fs::write(data.join("mirrors"), "x")?;
    let config = RunConfig::from_toml(&format!(
        "data_dir = '{}'\nimage = 'i'\nproxy_image = 'p'\n",
        data.display()
    ))?;
    let rec = reconciler(&l, l.deps.clone(), workspace_sweep(config)).await?;
    rec.recover().await?;
    l.finish().await
}

#[tokio::test]
async fn a_sweep_that_fails_stops_the_loop_before_it_closes_anything() -> Res<()> {
    let l = Loop::new().await?;
    let crashed = crashed_refiner(&l).await?;
    let sweep: Sweep = Box::new(|_| Box::pin(async { Err("podman is gone".to_owned()) }));
    let rec = reconciler(&l, l.deps.clone(), sweep).await?;

    let ended = rec.run(CancellationToken::new()).await;

    assert!(
        matches!(&ended, Err(ReconcilerError::Sweep(why)) if why == "podman is gone"),
        "{ended:?}"
    );
    let row = l.deps.stores.runs.get(crashed).await?.ok_or("no run")?;
    assert!(row.ended_at.is_none());
    l.finish().await
}

#[tokio::test]
async fn a_pass_after_an_auth_failed_run_starts_no_run() -> Res<()> {
    let l = Loop::new().await?;
    // The story is ready to start, as in the first test.
    l.queued().await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep()).await?;
    // A run of another item fails to sign in, during this server's lifetime.
    let other = ItemRef {
        key: "SH-9".into(),
        ..l.story()
    };
    let run = new_run(&other, Role::Refiner, 1);
    l.deps.stores.runs.start(&run).await?;
    l.deps
        .stores
        .runs
        .end(
            run.id,
            &RunEnd {
                stop_cause: StopCause::AuthFailed,
                verdict: None,
                cli_version: None,
                image_id: None,
                head_commit: None,
                worked: false,
            },
        )
        .await?;

    let steps = rec.pass(PollSource::Fresh).await?;
    rec.idle().await;

    assert_eq!(run_starts(&steps), 0, "{steps:?}");
    assert_eq!(l.runs(&l.story()).await?.len(), 0, "no run was started");
    l.finish().await
}

#[tokio::test]
async fn a_shutdown_gives_a_step_in_progress_its_grace_and_returns() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let gate = Gate::over(Arc::clone(&l.deps.driver));
    let rec = Arc::new(
        Reconciler::new(
            StepDeps {
                driver: gate.clone(),
                ..l.deps.clone()
            },
            l.rig.db.pool(),
            config(Duration::from_millis(100)),
            no_sweep(),
        )
        .await?,
    );
    let cancel = CancellationToken::new();
    let task = tokio::spawn({
        let (rec, cancel) = (Arc::clone(&rec), cancel.clone());
        async move { rec.run(cancel).await }
    });
    gate.entered.notified().await;

    cancel.cancel();

    // The run is held and never ends within the grace: it is cancelled and the loop returns.
    let ended = tokio::time::timeout(Duration::from_secs(60), task).await??;
    assert!(ended.is_ok(), "{ended:?}");
    rec.idle().await;
    l.finish().await
}

// No worker goes on when the server is gone: nobody would watch its caps.
// AC: TU-05.4
#[tokio::test]
async fn a_shutdown_cancels_a_run_that_outlasts_the_grace_and_it_uses_no_retry() -> Res<()> {
    let l = Loop::new().await?;
    epic_left_alone(&l).await?;
    l.seed(&l.story(), &[Target::Story(StoryState::Queued)])
        .await?;
    l.rig.script(&serde_json::json!({"hang": true}))?;
    let rec = Arc::new(
        Reconciler::new(
            l.deps.clone(),
            l.rig.db.pool(),
            config(Duration::from_millis(100)),
            no_sweep(),
        )
        .await?,
    );
    let cancel = CancellationToken::new();
    let task = tokio::spawn({
        let (rec, cancel) = (Arc::clone(&rec), cancel.clone());
        async move { rec.run(cancel).await }
    });
    eventually("the run to hang", || async {
        Ok(l.rig.world.file("script.json.hanging").exists())
    })
    .await?;

    cancel.cancel();
    let ended = tokio::time::timeout(Duration::from_secs(60), task).await??;

    assert!(ended.is_ok(), "{ended:?}");
    let runs = l.runs(&l.story()).await?;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].stop_cause, Some(StopCause::Cancelled));
    l.finish().await
}

#[tokio::test]
async fn a_trigger_wakes_the_loop_for_a_pass_on_the_last_poll() -> Res<()> {
    let l = Loop::new().await?;
    // The loop never queues the story on its own, so the test's move of it races no step of it.
    epic_left_alone(&l).await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep()).await?;
    let cancel = CancellationToken::new();
    let task = tokio::spawn({
        let (rec, cancel) = (Arc::clone(&rec), cancel.clone());
        async move { rec.run(cancel).await }
    });
    // The first pass found nothing to do for the story: it has no state yet.
    rec.idle().await;
    assert_eq!(l.runs(&l.story()).await?.len(), 0);

    // The story is queued behind the loop's back, and a trigger is all the loop gets.
    l.seed(&l.story(), &[Target::Story(StoryState::Queued)])
        .await?;
    rec.trigger();

    eventually("the refiner to start", || async {
        Ok(!l.runs(&l.story()).await?.is_empty())
    })
    .await?;
    cancel.cancel();
    let ended = tokio::time::timeout(Duration::from_secs(120), task).await??;
    assert!(ended.is_ok(), "{ended:?}");
    assert!(format!("{rec:?}").contains("Reconciler"));
    l.finish().await
}

#[tokio::test]
async fn a_pass_that_cannot_poll_fails_and_starts_nothing() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep()).await?;
    fs::remove_dir_all(&l.rig.world.planning_remote)?;

    let failed = rec.pass(PollSource::Fresh).await;

    assert!(
        matches!(failed, Err(ReconcilerError::Poll(_))),
        "{failed:?}"
    );
    assert_eq!(l.runs(&l.story()).await?.len(), 0);
    l.finish().await
}

#[tokio::test]
async fn a_step_that_fails_is_logged_and_leaves_its_item_free_for_the_next_pass() -> Res<()> {
    let l = Loop::with(Arc::new(Custom {
        intake_down: true,
        ..Custom::default()
    }))
    .await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep()).await?;

    let first = rec.pass(PollSource::Fresh).await?;
    rec.idle().await;

    // The decider is down: the intake step failed and moved nothing, so the next pass asks again.
    assert!(
        first.iter().any(|s| matches!(s, Step::IntakeStory { .. })),
        "{first:?}"
    );
    let second = rec.pass(PollSource::Last).await?;
    rec.idle().await;
    assert_eq!(first, second);
    l.finish().await
}

#[tokio::test]
async fn a_record_marked_but_not_ended_by_a_crash_is_finished_and_restarts_the_same_attempt()
-> Res<()> {
    let l = Loop::new().await?;
    let crashed = crashed_refiner(&l).await?;
    // The crash came between marking the record and ending it.
    l.deps.stores.runs.interrupt(crashed).await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep()).await?;

    rec.recover().await?;

    let row = l.deps.stores.runs.get(crashed).await?.ok_or("no run")?;
    assert!(row.ended_at.is_some() && row.interrupted_at.is_some());
    let steps = rec.pass(PollSource::Fresh).await?;
    rec.idle().await;
    assert!(starts(&steps, Role::Refiner, 1), "{steps:?}");
    assert!(!steps.iter().any(|s| matches!(s, Step::Retry { .. })));
    l.finish().await
}

/// The steps of `steps` for the item `key`.
fn of_item<'a>(steps: &'a [Step], key: &str) -> Vec<&'a Step> {
    steps
        .iter()
        .filter(|s| match s {
            Step::IntakeEpic { epic: item }
            | Step::ReviewSlicing { epic: item, .. }
            | Step::MergeSlicing { epic: item, .. }
            | Step::IntakeStory { story: item }
            | Step::StartRun { item, .. }
            | Step::Finish { item, .. }
            | Step::Retry { item, .. }
            | Step::Block { item, .. }
            | Step::PollPr { item, .. }
            | Step::Move { item, .. } => item.key == key,
        })
        .collect()
}

#[tokio::test]
async fn an_escalated_refiner_ends_blocked_through_the_passes() -> Res<()> {
    let l = Loop::with(Arc::new(Custom {
        escalate: true,
        ..Custom::default()
    }))
    .await?;
    l.queued().await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep()).await?;

    let first = rec.pass(PollSource::Fresh).await?;
    rec.idle().await;
    assert!(starts(&first, Role::Refiner, 1), "{first:?}");
    let second = rec.pass(PollSource::Last).await?;
    rec.idle().await;

    // One step for the story: its finish pushed the checkpoint and blocked it.
    assert_eq!(of_item(&second, STORY).len(), 1, "{second:?}");
    assert_eq!(l.state(&l.story()).await?, "blocked");
    let run = l.last_run(&l.story()).await?;
    assert_eq!(
        l.cause(&l.story()).await?,
        loom_core::state::Cause::Blocked {
            run: Some(run),
            note: format!("the refiner escalated in run {run}"),
        }
    );
    // Nothing is left to do for it: the loop does not spin.
    let third = rec.pass(PollSource::Last).await?;
    rec.idle().await;
    assert!(of_item(&third, STORY).is_empty(), "{third:?}");
    assert_eq!(l.runs(&l.story()).await?.len(), 1);
    l.finish().await
}

#[tokio::test]
async fn a_backlog_story_whose_intake_is_refused_ends_blocked_without_a_refiner() -> Res<()> {
    let l = Loop::with(Arc::new(Custom {
        story_intake: Some(loom_core::decider::IntakeVerdict::Questions {
            questions: vec!["which list?".into()],
        }),
        ..Custom::default()
    }))
    .await?;
    let wish = ItemRef {
        key: "SH-5".into(),
        epic: None,
        ..l.story()
    };
    let rec = reconciler(&l, l.deps.clone(), no_sweep()).await?;

    for _ in 0..4 {
        rec.pass(PollSource::Fresh).await?;
        rec.idle().await;
    }

    // Taken in, refused, and blocked with the questions; its refiner never ran (R-w).
    assert_eq!(l.state(&wish).await?, "blocked");
    let loom_core::state::Cause::Blocked { note, .. } = l.cause(&wish).await? else {
        return Err("not blocked".into());
    };
    assert!(note.contains("which list?"), "{note}");
    assert_eq!(l.runs(&wish).await?.len(), 0);
    let events = l
        .deps
        .stores
        .state
        .events(&wish.project, wish.kind, &wish.key)
        .await?;
    let path: Vec<&str> = events.iter().map(|e| e.to.name()).collect();
    assert_eq!(path, ["queued", "blocked"]);
    l.finish().await
}
