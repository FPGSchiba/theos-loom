//! The reconciler loop (spec R-c, R-d, R-e): passes, single flight, recovery after a restart, the
//! `AuthFailed` stop and the shutdown. Part of the `steps` test binary (included from `steps.rs`),
//! because it runs on the steps' world: the driver with the scripted fake `claude`, the fake `gh`,
//! the stand-in decider and a throwaway PostgreSQL.
//!
//! Passes are driven by hand (`Reconciler::pass`, `idle`) so that nothing here waits for a timer;
//! only the test of the running loop watches the database until the loop has done its work.

use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use loom::driver::{Captured, DriverError, RunPlan, RunResult, RunWatch, Settled, StartHook};
use loom::poll::Poller;
use loom::reconciler::{
    PollSource, Reconciler, ReconcilerConfig, ReconcilerError, Sweep, no_sweep, workspace_sweep,
};
use loom::step::{RunDriver, StepDeps};
use loom_core::decider::BoxFuture;
use loom_core::fault::{Fault, Place};
use loom_core::kit::{BRIEF_FORMAT, Brief, PLAN_ROOT, Role};
use loom_core::reconcile::Step;
use loom_core::run::{RunId, StopCause};
use loom_core::state::{EpicState, ItemRef, StoryState, Target};
use loom_run::config::RunConfig;
use loom_store::runs::{NewRun, RunEnd, RunInputs, RunRepo, RunRow};
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;

use crate::Custom;
use crate::holds::PATIENCE;
use crate::loop_world::Loop;
use crate::world::{Res, STORY};

/// A run driver that holds every run at its start until the test lets it go.
pub struct Gate {
    inner: Arc<dyn RunDriver>,
    calls: AtomicUsize,
    pub entered: Notify,
    pub release: Semaphore,
    /// From now on no run can be closed, and trying takes for ever.
    pub discards_hang: AtomicBool,
    /// Told when a run is to be closed while that hangs.
    pub discarding: Notify,
    /// The tasks of the runs die: the driver tells this end of them, and nothing of what they did.
    pub dies_with: Mutex<Option<StopCause>>,
    /// From now on no run can be closed: something of it still goes on.
    pub discards_fail: AtomicBool,
    /// How often a run was to be closed.
    pub discards: AtomicUsize,
    /// From now on a finish waits before it opens its run's capture, as a slow one does.
    pub finishes_wait: AtomicBool,
    /// How many finishes have waited so far.
    pub finishing: AtomicUsize,
    /// Lets one waiting finish go on.
    pub finish: Semaphore,
}

impl Gate {
    pub fn over(inner: Arc<dyn RunDriver>) -> Arc<Self> {
        Arc::new(Self {
            inner,
            calls: AtomicUsize::new(0),
            entered: Notify::new(),
            release: Semaphore::new(0),
            discards_hang: AtomicBool::new(false),
            discarding: Notify::new(),
            dies_with: Mutex::new(None),
            discards_fail: AtomicBool::new(false),
            discards: AtomicUsize::new(0),
            finishes_wait: AtomicBool::new(false),
            finishing: AtomicUsize::new(0),
            finish: Semaphore::new(0),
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
        watch: Arc<dyn RunWatch>,
    ) -> BoxFuture<'_, Result<RunResult, DriverError>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.entered.notify_one();
            if let Ok(permit) = self.release.acquire().await {
                permit.forget();
            }
            let dies = self.dies_with.lock().ok().and_then(|cause| cause.clone());
            if let Some(cause) = dies {
                watch.ends(&cause).await?;
                return Err(DriverError::Cancelled);
            }
            self.inner.run(plan, started, watch).await
        })
    }

    fn inspection<'a>(
        &'a self,
        slug: &'a str,
    ) -> BoxFuture<'a, Result<loom::inspect::InspectRepo, loom::inspect::InspectError>> {
        self.inner.inspection(slug)
    }

    fn settle<'a>(&'a self, row: &'a RunRow) -> BoxFuture<'a, Result<Settled, DriverError>> {
        self.inner.settle(row)
    }

    fn captured<'a>(
        &'a self,
        row: &'a RunRow,
    ) -> BoxFuture<'a, Result<Option<Captured>, DriverError>> {
        Box::pin(async move {
            if self.finishes_wait.load(Ordering::SeqCst) {
                self.finishing.fetch_add(1, Ordering::SeqCst);
                if let Ok(permit) = self.finish.acquire().await {
                    permit.forget();
                }
            }
            self.inner.captured(row).await
        })
    }

    fn discard<'a>(&'a self, row: &'a RunRow) -> BoxFuture<'a, Result<(), DriverError>> {
        self.discards.fetch_add(1, Ordering::SeqCst);
        if self.discards_fail.load(Ordering::SeqCst) {
            let goes_on = Fault::new(Place::Host, "its container does not stop");
            return Box::pin(async { Err(DriverError::Settle(goes_on)) });
        }
        if self.discards_hang.load(Ordering::SeqCst) {
            self.discarding.notify_one();
            return Box::pin(std::future::pending());
        }
        self.inner.discard(row)
    }

    fn running(&self) -> HashSet<RunId> {
        self.inner.running()
    }

    /// Every held run goes on into the driver, which cancels it.
    fn stop(&self) {
        self.inner.stop();
        self.release.add_permits(100);
    }
}

/// The loop's configuration: the timer never fires within a test.
pub fn config(shutdown_grace: Duration) -> ReconcilerConfig {
    ReconcilerConfig {
        poll_interval: Duration::from_secs(3600),
        max_runs: 4,
        shutdown_grace,
    }
}

pub fn reconciler(l: &Loop, deps: StepDeps, sweep: Sweep) -> Arc<Reconciler> {
    let config = config(Duration::from_secs(120));
    Arc::new(Reconciler::new(deps, l.rig.db.pool(), config, sweep))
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

pub fn new_run(item: &ItemRef, role: Role, attempt: u8) -> NewRun {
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
            repo: RunRepo {
                url: "u".into(),
                slug: crate::loop_world::COMPONENT_SLUG.into(),
                default_branch: "main".into(),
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
pub async fn epic_left_alone(l: &Loop) -> Res<()> {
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
pub async fn eventually<F, Fut>(what: &str, mut done: F) -> Res<()>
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
    let rec = reconciler(&l, l.deps.clone(), no_sweep());

    let first = rec.pass(PollSource::Last).await?;
    rec.idle().await;

    // No poll was there yet, so the pass made one; the refiner ran to its end.
    assert!(starts(&first, Role::Refiner, 1), "{first:?}");
    let runs = l.runs(&l.story()).await?;
    assert_eq!(runs.len(), 1);
    assert!(runs[0].ended_at.is_some());
    // The run's end is what the next pass reads: its verdict, Loom's work after that, the next role.
    let settle = rec.pass(PollSource::Last).await?;
    rec.idle().await;
    assert!(
        settle.iter().any(|s| matches!(s, Step::Settle { .. })),
        "{settle:?}"
    );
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
    let rec = reconciler(&l, l.deps.clone(), no_sweep());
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
    );

    // Two triggers at once.
    let (a, b) = tokio::join!(rec.pass(PollSource::Last), rec.pass(PollSource::Fresh));
    let (a, b) = (a?, b?);
    tokio::time::timeout(PATIENCE, gate.entered.notified()).await?;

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
    );
    // The story's run is held at its start, before its record; a second story is queued then.
    rec.pass(PollSource::Fresh).await?;
    tokio::time::timeout(PATIENCE, gate.entered.notified()).await?;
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
    let rec = reconciler(&l, l.deps.clone(), sweep);

    rec.recover().await?;

    // What the sweep keeps is read from the records, so the run had ended by then.
    assert_eq!(open_at_sweep.load(Ordering::SeqCst), 0);
    assert!(!data.join("runs/leftover").exists());
    assert!(
        !data.join("captures").exists(),
        "the captures are swept too"
    );
    let row = l.deps.stores.runs.get(crashed).await?.ok_or("no run")?;
    assert!(row.ended_at.is_some());
    assert!(row.interrupted_at.is_some());
    assert!(row.closed_at.is_some(), "a refiner starts again");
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
    let rec = reconciler(&l, l.deps.clone(), workspace_sweep(config));
    rec.recover().await?;
    l.finish().await
}

#[tokio::test]
async fn a_sweep_that_fails_stops_the_loop_before_it_closes_anything() -> Res<()> {
    let l = Loop::new().await?;
    let crashed = crashed_refiner(&l).await?;
    let sweep: Sweep = Box::new(|_| Box::pin(async { Err("podman is gone".to_owned()) }));
    let rec = reconciler(&l, l.deps.clone(), sweep);

    let ended = rec.run(CancellationToken::new()).await;

    assert!(
        matches!(&ended, Err(ReconcilerError::Sweep(why)) if why == "podman is gone"),
        "{ended:?}"
    );
    let row = l.deps.stores.runs.get(crashed).await?.ok_or("no run")?;
    assert!(row.closed_at.is_none());
    l.finish().await
}

// Jann edits an epic whose slicing blocked: it goes back to intake, and nobody will ever finish the
// slicer's run. Its data does not wait for a restart.
// AC: TU-05.4, TU-05.6
#[tokio::test]
async fn a_run_its_item_moved_on_from_is_closed_by_the_next_pass() -> Res<()> {
    let l = Loop::new().await?;
    l.slicing().await?;
    let slicer = Step::StartRun {
        item: l.epic(),
        role: Role::Slicer,
        attempt: 1,
    };
    loom::step::execute(&l.deps, &slicer).await?;
    let run = l.last_run(&l.epic()).await?;
    let runs = &l.deps.stores.runs;
    let open = new_run(&l.story(), Role::Refiner, 1);
    runs.start(&open).await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());
    let back = [EpicState::Blocked, EpicState::Intake].map(Target::Epic);
    l.seed(&l.epic(), &back).await?;
    assert!(l.run_dir(run).exists());

    rec.pass(PollSource::Fresh).await?;
    rec.idle().await;

    let row = runs.get(run).await?.ok_or("no run")?;
    assert!(row.closed_at.is_some() && row.verdict.is_none(), "{row:?}");
    assert!(!l.run_dir(run).exists());
    let inspection = l.deps.driver.inspection("shop/planning").await?;
    let refs = crate::world::git(inspection.path(), &["for-each-ref", "refs/runs/"])?;
    assert_eq!(refs, "");
    // The record nobody works on is ended first (spec P05 §11.7), and then it is over too.
    let row = runs.get(open.id).await?.ok_or("no run")?;
    assert!(row.interrupted_at.is_some() && row.closed_at.is_some());
    l.finish().await
}

// Nobody settles such a run any more, so the pass that closes it stops it first. While that fails its
// data stays, and the run is not closed.
// AC: TU-05.4
#[tokio::test]
async fn a_run_that_may_still_go_on_is_stopped_before_it_is_closed() -> Res<()> {
    let l = Loop::new().await?;
    l.slicing().await?;
    let marker = l.rig.world.file("session-stays");
    fs::write(&marker, "")?;
    let slicer = Step::StartRun {
        item: l.epic(),
        role: Role::Slicer,
        attempt: 1,
    };
    loom::step::execute(&l.deps, &slicer).await?;
    let run = l.last_run(&l.epic()).await?;
    let back = [EpicState::Blocked, EpicState::Intake].map(Target::Epic);
    l.seed(&l.epic(), &back).await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());

    for stays in [true, false] {
        if !stays {
            fs::remove_file(&marker)?;
        }
        rec.pass(PollSource::Fresh).await?;
        rec.idle().await;
        let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
        assert_eq!(row.closed_at.is_none(), stays, "{row:?}");
        assert_eq!(l.run_dir(run).join("work/.git").exists(), stays);
    }
    l.finish().await
}

// A run that is over and that nobody closed, as a crash or a container that stayed leaves it, does not
// wait for a restart, though it is its item's latest.
// AC: TU-05.4
#[tokio::test]
async fn a_failed_run_that_was_not_closed_is_closed_by_the_next_pass() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    l.seed(&l.story(), &[Target::Story(StoryState::Refining)])
        .await?;
    let runs = &l.deps.stores.runs;
    let run = left_behind(&l, &l.story(), Role::Refiner, false).await?;
    runs.captured(run, "abc", "d1", &serde_json::json!([]))
        .await?;
    let failed = serde_json::json!({"failures": [{"check": "role", "what": "no"}]});
    runs.set_verdict(run, &failed).await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());

    rec.pass(PollSource::Fresh).await?;

    let row = runs.get(run).await?.ok_or("no run")?;
    assert!(row.closed_at.is_some(), "{row:?}");
    assert!(!l.run_dir(run).exists());
    rec.idle().await;
    l.finish().await
}

// What the records keep for their items is not known then, and finished work may be among it.
// AC: TU-05.4
#[tokio::test]
async fn a_start_that_cannot_read_the_records_sweeps_and_closes_nothing() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let refining = [Target::Story(StoryState::Refining)];
    l.seed(&l.story(), &refining).await?;
    let run = left_behind(&l, &l.story(), Role::Refiner, false).await?;
    sqlx::query("update runs set attempt = 1000")
        .execute(l.rig.db.pool())
        .await?;
    let swept = Arc::new(AtomicUsize::new(0));
    let sweep: Sweep = {
        let swept = Arc::clone(&swept);
        Box::new(move |_| {
            swept.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        })
    };
    let rec = reconciler(&l, l.deps.clone(), sweep);

    let refused = rec.recover().await;

    assert!(
        matches!(&refused, Err(ReconcilerError::Store(e)) if e.to_string().contains("corrupt")),
        "{refused:?}"
    );
    assert_eq!(swept.load(Ordering::SeqCst), 0);
    let (closed,): (bool,) = sqlx::query_as("select closed_at is not null from runs where id = $1")
        .bind(run.0)
        .fetch_one(l.rig.db.pool())
        .await?;
    assert!(!closed);
    l.finish().await
}

// An implementer that an outage ended is settled, and its step starts again with its attempt: the
// retry is for what the worker fails.
// AC: TU-05.4
#[tokio::test]
async fn an_implementer_that_an_outage_ended_starts_again_with_its_attempt() -> Res<()> {
    let l = Loop::new().await?;
    epic_left_alone(&l).await?;
    let refined = [
        Target::Story(StoryState::Queued),
        Target::Story(StoryState::Refining),
        Target::Story(StoryState::Refined),
    ];
    l.seed(&l.story(), &refined).await?;
    l.rig.script(&serde_json::json!({"last_lines": [
        {"type": "system", "subtype": "api_retry", "attempt": 10, "error_status": 529,
         "error": "overloaded_error"},
        {"type": "result", "subtype": "error_during_execution", "is_error": true, "result": "away"},
    ], "skip": ["push", "pr"]}))?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());
    let first = rec.pass(PollSource::Fresh).await?;
    rec.idle().await;
    assert!(starts(&first, Role::Implementer, 1), "{first:?}");
    let run = l.last_run(&l.story()).await?;

    let settle = rec.pass(PollSource::Last).await?;
    rec.idle().await;
    let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
    l.rig.script(&serde_json::json!({}))?;
    let again = rec.pass(PollSource::Last).await?;
    rec.idle().await;

    assert!(
        matches!(of_item(&settle, STORY)[..], [Step::Settle { .. }]),
        "{settle:?}"
    );
    assert!(row.closed_at.is_some() && row.verdict.is_none(), "{row:?}");
    assert!(starts(&again, Role::Implementer, 1), "{again:?}");
    assert_eq!(l.runs(&l.story()).await?.len(), 2);
    l.finish().await
}

/// A run of `item` by `role` with a clone and a capture folder of its own; ended, unless it is `open`.
async fn left_behind(l: &Loop, item: &ItemRef, role: Role, open: bool) -> Res<RunId> {
    let run = new_run(item, role, 1);
    let runs = &l.deps.stores.runs;
    runs.start(&run).await?;
    for folder in ["runs", "captures"] {
        let dir = l.rig.world.data.join(folder).join(run.id.to_string());
        fs::create_dir_all(dir.join("work"))?;
        fs::write(dir.join("work/file"), "x")?;
    }
    if !open {
        let end = RunEnd {
            stop_cause: StopCause::Completed,
            verdict: None,
            cli_version: None,
            image_id: None,
            head_commit: None,
            worked: true,
        };
        runs.end(run.id, &end).await?;
    }
    Ok(run.id)
}

// The dangerous part of a start: finished work is never thrown away, and everything else goes.
// AC: TU-05.4, TU-05.6
#[tokio::test]
async fn a_start_keeps_the_data_of_the_runs_their_items_need_and_closes_every_other() -> Res<()> {
    let l = Loop::new().await?;
    let runs = &l.deps.stores.runs;
    let passed = serde_json::json!({"failures": [], "notes": []});
    let failed = serde_json::json!({"failures": [{"check": "role", "what": "no"}]});
    let story = |key: &str| ItemRef {
        key: key.into(),
        ..l.story()
    };
    let refining = [
        Target::Story(StoryState::Queued),
        Target::Story(StoryState::Refining),
    ];
    let implementing = [
        Target::Story(StoryState::Refined),
        Target::Story(StoryState::Implementing),
    ];
    l.slicing().await?;
    for n in 11..=17 {
        l.seed(&story(&format!("SH-{n}")), &refining).await?;
    }
    for n in [11, 12] {
        l.seed(&story(&format!("SH-{n}")), &implementing).await?;
    }
    // Kept: an implementer that a crash cut off, one that is not captured, a refiner that is not
    // judged, one that passed, and one whose checkpoint is to be pushed.
    let crashed = left_behind(&l, &story("SH-11"), Role::Implementer, true).await?;
    let ended = left_behind(&l, &story("SH-12"), Role::Implementer, false).await?;
    let mut keep = vec![crashed, ended];
    for (key, verdict) in [("SH-13", None), ("SH-14", Some(&passed)), ("SH-15", None)] {
        let run = left_behind(&l, &story(key), Role::Refiner, false).await?;
        runs.captured(run, "abc", "d1", &serde_json::json!([]))
            .await?;
        if let Some(verdict) = verdict {
            runs.set_verdict(run, verdict).await?;
        }
        keep.push(run);
    }
    sqlx::query(
        "insert into decider_calls (run_id, seq, ask, reply, at) values \
         ($1, 1, '{}'::jsonb, '{\"outcome\": \"escalated\"}'::jsonb, now())",
    )
    .bind(keep[4].0)
    .execute(l.rig.db.pool())
    .await?;
    // Not needed: a refiner that a crash cut off, one that failed, a run of a story that moved on, and
    // a slicer whose pull request is open.
    let mut over = vec![left_behind(&l, &story("SH-16"), Role::Refiner, true).await?];
    let run = left_behind(&l, &story("SH-17"), Role::Refiner, false).await?;
    runs.captured(run, "abc", "d1", &serde_json::json!([]))
        .await?;
    runs.set_verdict(run, &failed).await?;
    over.push(run);
    l.seed(&l.story(), &refining).await?;
    over.push(left_behind(&l, &l.story(), Role::Refiner, false).await?);
    l.seed(&l.story(), &implementing[..1]).await?;
    let run = left_behind(&l, &l.epic(), Role::Slicer, false).await?;
    runs.captured(run, "abc", "d1", &serde_json::json!([]))
        .await?;
    runs.set_verdict(run, &passed).await?;
    runs.pr("shop/planning", 7, &l.epic(), run).await?;
    over.push(run);
    let config = RunConfig::from_toml(&format!(
        "data_dir = '{}'\nimage = 'i'\nproxy_image = 'p'\n",
        l.rig.world.data.display()
    ))?;
    let rec = reconciler(&l, l.deps.clone(), workspace_sweep(config));

    // Twice: a start that is cut off is followed by another.
    for _ in 0..2 {
        rec.recover().await?;

        for (needed, all) in [(true, &keep), (false, &over)] {
            for (n, run) in all.iter().enumerate() {
                let row = runs.get(*run).await?.ok_or("no run")?;
                assert!(row.ended_at.is_some(), "{needed} {n}");
                assert_eq!(row.closed_at.is_none(), needed, "{n} {row:?}");
                for folder in ["runs", "captures"] {
                    let dir = l.rig.world.data.join(folder).join(run.to_string());
                    assert_eq!(dir.join("work/file").exists(), needed, "{folder} {n}");
                }
            }
        }
    }
    l.finish().await
}

#[tokio::test]
async fn a_shutdown_gives_a_step_in_progress_its_grace_and_returns() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let gate = Gate::over(Arc::clone(&l.deps.driver));
    let rec = Arc::new(Reconciler::new(
        StepDeps {
            driver: gate.clone(),
            ..l.deps.clone()
        },
        l.rig.db.pool(),
        config(Duration::from_millis(100)),
        no_sweep(),
    ));
    let cancel = CancellationToken::new();
    let task = tokio::spawn({
        let (rec, cancel) = (Arc::clone(&rec), cancel.clone());
        async move { rec.run(cancel).await }
    });
    tokio::time::timeout(PATIENCE, gate.entered.notified()).await?;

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
    let rec = Arc::new(Reconciler::new(
        l.deps.clone(),
        l.rig.db.pool(),
        config(Duration::from_millis(100)),
        no_sweep(),
    ));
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
    assert_eq!(l.hold_history().await?, [], "a shutdown is no fault");
    l.finish().await
}

#[tokio::test]
async fn a_trigger_wakes_the_loop_for_a_pass_on_the_last_poll() -> Res<()> {
    let l = Loop::new().await?;
    // The loop never queues the story on its own, so the test's move of it races no step of it.
    epic_left_alone(&l).await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());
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
async fn a_pass_that_cannot_poll_and_has_no_earlier_poll_fails_and_starts_nothing() -> Res<()> {
    let mut l = Loop::new().await?;
    l.queued().await?;
    l.deps.poller = Arc::new(Poller::new(l.deps.poller.config().clone()));
    let rec = reconciler(&l, l.deps.clone(), no_sweep());
    fs::remove_dir_all(&l.rig.world.planning_remote)?;

    let failed = rec.pass(PollSource::Fresh).await;

    assert!(
        matches!(failed, Err(ReconcilerError::Poll(_))),
        "{failed:?}"
    );
    // Until its next try there is nothing to decide from.
    assert_eq!(rec.pass(PollSource::Fresh).await?, []);
    assert_eq!(l.runs(&l.story()).await?.len(), 0);
    l.finish().await
}

/// What is logged, as text.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if let Ok(mut text) = self.0.lock() {
            text.extend_from_slice(bytes);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

// A run whose container does not stop: that costs seconds each time, and is the same news each time.
// AC: TU-05.4
#[tokio::test]
async fn a_run_that_cannot_be_closed_is_told_once_and_tried_again_only_by_a_pass_that_polls()
-> Res<()> {
    let l = Loop::new().await?;
    epic_left_alone(&l).await?;
    let over = new_run(&l.epic(), Role::Slicer, 1);
    l.deps.stores.runs.start(&over).await?;
    let gate = Gate::over(Arc::clone(&l.deps.driver));
    gate.discards_fail.store(true, Ordering::SeqCst);
    gate.release.add_permits(100);
    let deps = StepDeps {
        driver: gate.clone(),
        ..l.deps.clone()
    };
    let rec = reconciler(&l, deps, no_sweep());
    let log = Log::default();
    let to = log.clone();
    let subscriber = tracing_subscriber::fmt().with_writer(move || to.clone());
    let _logging = tracing::subscriber::set_default(subscriber.finish());

    for (source, tried) in [
        (PollSource::Last, 1),
        (PollSource::Last, 1),
        (PollSource::Fresh, 2),
        (PollSource::Last, 2),
    ] {
        rec.pass(source).await?;
        rec.idle().await;
        assert_eq!(gate.discards.load(Ordering::SeqCst), tried, "{source:?}");
    }
    gate.discards_fail.store(false, Ordering::SeqCst);
    rec.pass(PollSource::Fresh).await?;
    rec.idle().await;

    let row = l.deps.stores.runs.get(over.id).await?.ok_or("no run")?;
    assert!(row.closed_at.is_some());
    let text = log.0.lock().map_err(|e| e.to_string())?.clone();
    let text = String::from_utf8(text)?;
    assert_eq!(text.matches("the run is not closed").count(), 1, "{text}");
    assert_eq!(text.matches("nothing is left to do").count(), 1, "{text}");
    l.finish().await
}

#[tokio::test]
async fn a_step_that_fails_leaves_its_item_free_for_the_next_try() -> Res<()> {
    let l = Loop::with(Arc::new(Custom {
        intake_down: true,
        ..Custom::default()
    }))
    .await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());

    let first = rec.pass(PollSource::Fresh).await?;
    rec.idle().await;

    // The decider is down: the intake steps failed and moved nothing, so they are asked for again.
    assert!(
        first.iter().any(|s| matches!(s, Step::IntakeStory { .. })),
        "{first:?}"
    );
    assert_eq!(rec.pass(PollSource::Last).await?, [], "not before");
    l.gaps_pass().await?;
    let second = rec.pass(PollSource::Last).await?;
    rec.idle().await;
    assert_eq!(second.len(), 1, "one try of the decider: {second:?}");
    assert!(first.contains(&second[0]), "{second:?}");
    l.finish().await
}

#[tokio::test]
async fn a_record_marked_but_not_ended_by_a_crash_is_finished_and_restarts_the_same_attempt()
-> Res<()> {
    let l = Loop::new().await?;
    let crashed = crashed_refiner(&l).await?;
    // The crash came between marking the record and ending it.
    l.deps.stores.runs.interrupt(crashed).await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());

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
pub fn of_item<'a>(steps: &'a [Step], key: &str) -> Vec<&'a Step> {
    steps
        .iter()
        .filter(|s| match s {
            Step::IntakeEpic { epic: item }
            | Step::ReviewSlicing { epic: item, .. }
            | Step::MergeSlicing { epic: item, .. }
            | Step::IntakeStory { story: item }
            | Step::StartRun { item, .. }
            | Step::Settle { item, .. }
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
    let rec = reconciler(&l, l.deps.clone(), no_sweep());

    let first = rec.pass(PollSource::Fresh).await?;
    rec.idle().await;
    assert!(starts(&first, Role::Refiner, 1), "{first:?}");
    let settle = rec.pass(PollSource::Last).await?;
    rec.idle().await;
    assert!(
        matches!(of_item(&settle, STORY)[..], [Step::Settle { .. }]),
        "{settle:?}"
    );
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
    let rec = reconciler(&l, l.deps.clone(), no_sweep());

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
