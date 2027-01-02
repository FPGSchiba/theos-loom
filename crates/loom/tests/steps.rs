//! The loop's steps (spec §5.3): each step of `loom::step` executed against the driver with the
//! local launcher, the scripted fake `claude`, local bare remotes, the fake `gh`, a throwaway
//! PostgreSQL and the test stand-in. Linux, like the driver's socket.
#![cfg(unix)]
// Test code throughout.
#![cfg(test)]

#[cfg(target_os = "linux")]
#[path = "support/capture_image.rs"]
mod capture_image;
#[path = "steps/edges.rs"]
mod edges;
#[path = "steps/faults.rs"]
mod faults;
#[path = "steps/holds.rs"]
mod holds;
#[path = "steps/holds_end.rs"]
mod holds_end;
#[path = "steps/holds_written.rs"]
mod holds_written;
#[path = "steps/hostile_clone.rs"]
mod hostile_clone;
#[path = "steps/loop_fake.rs"]
mod loop_fake;
#[path = "steps/world.rs"]
mod loop_world;
#[path = "steps/reconciler.rs"]
mod reconciler;
#[path = "steps/sandbox.rs"]
mod sandbox;
#[path = "steps/slicings.rs"]
mod slicings;
mod support;
#[path = "driver/world.rs"]
mod world;

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use loom::reconciler::{PollSource, Reconciler, ReconcilerConfig, no_sweep};
use loom::step::{Remote, StepError, execute};
use loom_core::decider::{
    ApprovalCall, BoxFuture, Decider, DeciderContext, DeciderError, IntakeVerdict, SlicingPr,
    SlicingVerdict,
};
use loom_core::kit::{AskDecider, DecidedBy, DeciderReply, Outcome, Role};
use loom_core::reconcile::Step;
use loom_core::run::{RunId, StopCause};
use loom_core::state::{Cause, EpicState, ItemKind, ItemRef, StoryState, Target};
use loom_store::runs::PrState;
use serde_json::json;
use support::stand_in::{ANSWER, StandIn};
use world::{EPIC, Res, STORY, failing, git};

/// The epic's folder in the planning fixture: the brief's `epic`.
const EPIC_FOLDER: &str = "components/web/initiative-shop/tickets/epic-cart";

use loop_world::{COMPONENT_SLUG, Loop, PLANNING_SLUG, has_branch, tip};

/// The stand-in, with the calls a test wants to decide differently.
#[derive(Default)]
struct Custom {
    inner: StandIn,
    escalate: bool,
    slicing: Option<SlicingVerdict>,
    /// The verdict on the first slicing only; the next one gets `slicing`'s or the stand-in's.
    first_slicing: std::sync::Mutex<Option<SlicingVerdict>>,
    intake_down: bool,
    /// The decider is away: it does not say that it is there.
    away: AtomicBool,
    /// The decider never answers the question whether it is there.
    silent: AtomicBool,
    /// The next intake finds the decider away.
    misses_an_intake: AtomicBool,
    /// The epic whose intake makes the decider fail.
    chokes_on: Option<String>,
    /// The verdict on every backlog story's intake, instead of the stand-in's.
    story_intake: Option<IntakeVerdict>,
}

impl Decider for Custom {
    fn available(&self) -> BoxFuture<'_, Result<(), DeciderError>> {
        if self.silent.load(Ordering::SeqCst) {
            return Box::pin(std::future::pending());
        }
        let there = if self.away.load(Ordering::SeqCst) {
            Err(DeciderError::Unavailable("gone home".into()))
        } else {
            Ok(())
        };
        Box::pin(async { there })
    }

    fn answer<'a>(
        &'a self,
        ask: &'a AskDecider,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        if self.escalate {
            return Box::pin(async {
                Ok(DeciderReply {
                    outcome: Outcome::Escalated,
                    answer: "A human decides.".into(),
                    reasons: vec![],
                    decided_by: DecidedBy::StandIn,
                })
            });
        }
        self.inner.answer(ask, ctx)
    }

    fn approve<'a>(
        &'a self,
        ask: &'a AskDecider,
        ctx: &'a DeciderContext,
        call: &'a ApprovalCall<'a>,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        if self.escalate {
            return self.answer(ask, ctx);
        }
        self.inner.approve(ask, ctx, call)
    }

    fn review_slicing<'a>(
        &'a self,
        pr: &'a SlicingPr,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<SlicingVerdict, DeciderError>> {
        let first = self
            .first_slicing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        match first.or_else(|| self.slicing.clone()) {
            Some(verdict) => Box::pin(async move { Ok(verdict) }),
            None => self.inner.review_slicing(pr, ctx),
        }
    }

    fn intake_epic<'a>(
        &'a self,
        epic: &'a ItemRef,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        if self.intake_down || self.misses_an_intake.swap(false, Ordering::SeqCst) {
            return Box::pin(async { Err(DeciderError::Unavailable("down".into())) });
        }
        if self.chokes_on.as_ref() == Some(&epic.key) {
            return Box::pin(async { Err(DeciderError::Failed("out of ideas".into())) });
        }
        self.inner.intake_epic(epic, ctx)
    }

    fn intake_story<'a>(
        &'a self,
        story: &'a ItemRef,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        if self.intake_down {
            return Box::pin(async { Err(DeciderError::Unavailable("down".into())) });
        }
        if let Some(verdict) = self.story_intake.clone() {
            return Box::pin(async move { Ok(verdict) });
        }
        self.inner.intake_story(story, ctx)
    }
}

/// Executes `step`. A run it started is settled too, as the next pass of the loop does before
/// anything else of the item.
async fn step(l: &Loop, step: Step) -> Result<(), StepError> {
    execute(&l.deps, &step).await?;
    match step {
        Step::StartRun { item, .. } | Step::Retry { item, .. } => settled(l, item).await,
        Step::IntakeEpic { .. }
        | Step::IntakeStory { .. }
        | Step::Settle { .. }
        | Step::Finish { .. }
        | Step::Block { .. }
        | Step::ReviewSlicing { .. }
        | Step::MergeSlicing { .. }
        | Step::PollPr { .. }
        | Step::Move { .. } => Ok(()),
    }
}

/// Settles the latest run of `item`, unless it is closed or has its verdict.
async fn settled(l: &Loop, item: ItemRef) -> Result<(), StepError> {
    let runs = l.runs(&item).await;
    let runs = runs.map_err(|e| StepError::Plan(e.to_string()))?;
    let Some(run) = runs
        .last()
        .filter(|r| r.closed_at.is_none() && r.verdict.is_none())
        .map(|r| r.id)
    else {
        return Ok(());
    };
    execute(&l.deps, &Step::Settle { item, run }).await
}

fn start(item: ItemRef, role: Role, attempt: u8) -> Step {
    Step::StartRun {
        item,
        role,
        attempt,
    }
}

/// The story queued, its refiner run and finished: the story is `refined` and its branch pushed.
async fn refined(l: &Loop) -> Res<RunId> {
    l.queued().await?;
    step(l, start(l.story(), Role::Refiner, 1)).await?;
    let run = l.last_run(&l.story()).await?;
    step(
        l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;
    assert_eq!(l.state(&l.story()).await?, "refined");
    Ok(run)
}

/// The implementer's run on a refined story.
async fn implemented(l: &Loop) -> Res<RunId> {
    step(l, start(l.story(), Role::Implementer, 1)).await?;
    l.last_run(&l.story()).await
}

#[tokio::test]
async fn a_refiner_run_is_pushed_after_its_verdict_and_the_story_is_refined() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;

    step(&l, start(l.story(), Role::Refiner, 1)).await?;

    // The story moved into `refining` for the run, before the run started.
    assert_eq!(l.state(&l.story()).await?, "refining");
    let run = l.last_run(&l.story()).await?;
    assert_eq!(l.cause(&l.story()).await?, Cause::RunStarted { run });
    let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
    assert_eq!((row.attempt, row.role), (1, Role::Refiner));
    assert_eq!(l.rig.report()?["env"]["LOOM_ROLE"], "refiner");
    assert!(row.ended_at.is_some());
    // Nothing is on the remote until Loom pushes the checked work (R-g).
    assert!(!has_branch(&l.rig.world.component, "story/SH-2"));

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    assert_eq!(l.state(&l.story()).await?, "refined");
    assert_eq!(l.cause(&l.story()).await?, Cause::RunSucceeded { run });
    let head = row.head_commit.ok_or("no head")?;
    assert_eq!(tip(&l.rig.world.component, "story/SH-2"), head);
    assert!(!l.run_dir(run).exists(), "the clone is removed");
    assert!(
        l.rig.captured(run).await?.is_none(),
        "the capture is removed"
    );
    l.finish().await
}

#[tokio::test]
async fn an_escalated_refiner_is_pushed_as_a_checkpoint_and_the_story_blocks() -> Res<()> {
    let l = Loop::with(Arc::new(Custom {
        escalate: true,
        ..Custom::default()
    }))
    .await?;
    l.queued().await?;
    step(&l, start(l.story(), Role::Refiner, 1)).await?;
    let run = l.last_run(&l.story()).await?;

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    // The checkpoint is on the remote, and the same step blocked the story with the escalation.
    assert!(has_branch(&l.rig.world.component, "story/SH-2"));
    let note = format!("the refiner escalated in run {run}");
    assert_eq!(l.state(&l.story()).await?, "blocked");
    assert_eq!(
        l.cause(&l.story()).await?,
        Cause::Blocked {
            run: Some(run),
            note
        }
    );
    l.finish().await
}

// H4: the refiner's push carries its design and plan only; a worker that committed more is
// blocked with the paths named, and nothing is pushed.
// AC: TU-05.1
#[tokio::test]
async fn a_refiner_that_changed_more_than_its_documents_is_blocked_and_not_pushed() -> Res<()> {
    let l = Loop::new().await?;
    l.rig
        .script(&json!({"commit_files": {"src/sneaky.rs": "fn main() {}\n"}}))?;
    l.queued().await?;
    step(&l, start(l.story(), Role::Refiner, 1)).await?;
    let run = l.last_run(&l.story()).await?;
    let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
    assert!(
        row.verdict
            .as_ref()
            .is_some_and(|v| v["failures"] == json!([])),
        "the refiner passed its check: {:?}",
        row.verdict
    );

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    assert_eq!(l.state(&l.story()).await?, "blocked");
    let Cause::Blocked { note, .. } = l.cause(&l.story()).await? else {
        return Err("not a block".into());
    };
    let design = row.inputs.brief.design_path.clone().ok_or("no design")?;
    assert!(
        note.contains("src/sneaky.rs") && note.contains(&design) && note.contains(&run.to_string()),
        "{note}"
    );
    assert!(!has_branch(&l.rig.world.component, "story/SH-2"));
    assert!(l.rig.captured(run).await?.is_none());
    l.finish().await
}

// The checkpoint of an escalated refiner is limited the same way: the story blocks with both.
// AC: TU-05.1
#[tokio::test]
async fn an_escalated_refiner_whose_checkpoint_changed_more_is_blocked_with_both_reasons() -> Res<()>
{
    let l = Loop::with(Arc::new(Custom {
        escalate: true,
        ..Custom::default()
    }))
    .await?;
    l.rig
        .script(&json!({"commit_files": {"src/sneaky.rs": "fn main() {}\n"}}))?;
    l.queued().await?;
    step(&l, start(l.story(), Role::Refiner, 1)).await?;
    let run = l.last_run(&l.story()).await?;

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    let Cause::Blocked { note, .. } = l.cause(&l.story()).await? else {
        return Err("not a block".into());
    };
    assert!(
        note.contains(&format!("the refiner escalated in run {run}"))
            && note.contains("src/sneaky.rs"),
        "{note}"
    );
    assert!(!has_branch(&l.rig.world.component, "story/SH-2"));
    l.finish().await
}

#[tokio::test]
async fn an_implementer_run_gets_its_pull_request_completed_and_the_story_goes_in_review() -> Res<()>
{
    let l = Loop::new().await?;
    refined(&l).await?;
    step(&l, start(l.story(), Role::Implementer, 1)).await?;
    assert_eq!(l.state(&l.story()).await?, "implementing");
    let run = l.last_run(&l.story()).await?;

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    assert_eq!(l.state(&l.story()).await?, "in-review");
    assert_eq!(l.cause(&l.story()).await?, Cause::PrOpened { pr: 42 });
    // The pull request is recorded for the story, by this run.
    let pr = l
        .deps
        .stores
        .runs
        .pr_for(COMPONENT_SLUG, 42)
        .await?
        .ok_or("no pull request is recorded")?;
    assert_eq!(
        (pr.story.as_str(), pr.run, pr.state),
        (STORY, run, PrState::Open)
    );
    // Its body got the "Loom" section, after what the worker wrote (R-n).
    let edits = l.bodies()?;
    assert_eq!(edits.len(), 1, "{edits:?}");
    let body = edits.first().ok_or("no body")?;
    assert!(body.starts_with("Builds SH-2."), "{body}");
    assert!(body.contains("Loom-Story: SH-2"), "{body}");
    for part in [
        "\n## Loom\n",
        "- Story: `SH-2`",
        "(refiner, attempt 1)",
        "(implementer, attempt 1)",
        "- Kit: `main` (1.0.0)",
        "task-implementer 1 allowed, 0 denied",
        "task-reviewer 1 allowed, 0 denied",
        ANSWER,
    ] {
        assert!(body.contains(part), "{part} is not in {body}");
    }
    assert!(!l.run_dir(run).exists());
    l.finish().await
}

#[tokio::test]
async fn a_refiner_that_fails_once_is_retried_in_a_new_clone_and_passes() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    l.rig.script(&failing())?;
    step(&l, start(l.story(), Role::Refiner, 1)).await?;
    let first = l.last_run(&l.story()).await?;
    // The failed run's clone is not kept: nothing of it is pushed.
    assert!(!l.run_dir(first).exists());
    l.rig.script(&json!({}))?;

    step(
        &l,
        Step::Retry {
            item: l.story(),
            role: Role::Refiner,
            failed: first,
        },
    )
    .await?;

    let runs = l.runs(&l.story()).await?;
    assert_eq!(runs.len(), 2);
    let second = &runs[1];
    assert_eq!(second.attempt, 2);
    assert_ne!(second.id, first);
    assert!(second.verdict.is_some(), "the second run passed its check");
    assert_eq!(l.state(&l.story()).await?, "refining");
    l.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_second_failure_blocks_the_story_with_a_cause_naming_both_runs() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    l.rig.script(&failing())?;
    step(&l, start(l.story(), Role::Refiner, 1)).await?;
    let first = l.last_run(&l.story()).await?;
    step(
        &l,
        Step::Retry {
            item: l.story(),
            role: Role::Refiner,
            failed: first,
        },
    )
    .await?;
    let second = l.last_run(&l.story()).await?;
    assert_ne!(first, second);
    assert_eq!(l.state(&l.story()).await?, "refining");

    let note = format!("the refiner failed twice; run {first}: failed; run {second}: failed");
    step(
        &l,
        Step::Block {
            item: l.story(),
            runs: vec![first, second],
            note: note.clone(),
        },
    )
    .await?;

    assert_eq!(l.state(&l.story()).await?, "blocked");
    let Cause::Blocked { run, note } = l.cause(&l.story()).await? else {
        return Err("not a block".into());
    };
    assert_eq!(run, Some(second));
    assert!(note.contains(&first.to_string()) && note.contains(&second.to_string()));
    // Blocking again changes nothing, and a run the reconciler left out of the note is added.
    step(
        &l,
        Step::Block {
            item: l.story(),
            runs: vec![first, second],
            note,
        },
    )
    .await?;
    assert_eq!(
        l.deps
            .stores
            .state
            .events("shop", ItemKind::Story, STORY)
            .await?
            .len(),
        3
    );
    l.finish().await
}

#[tokio::test]
async fn a_block_adds_the_runs_its_note_leaves_out() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let run = RunId::new();

    step(
        &l,
        Step::Block {
            item: l.story(),
            runs: vec![run],
            note: "nothing named".into(),
        },
    )
    .await?;

    let Cause::Blocked { note, .. } = l.cause(&l.story()).await? else {
        return Err("not a block".into());
    };
    assert_eq!(note, format!("nothing named (runs {run})"));
    l.finish().await
}

/// A failed implementer run that pushed its branch and opened no pull request, and the pull
/// request of its attempt as GitHub would show it.
async fn failed_implementer(l: &Loop) -> Res<(RunId, RunId)> {
    let refiner = refined(l).await?;
    l.rig.script(&json!({"skip": ["pr"]}))?;
    let run = implemented(l).await?;
    let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
    assert!(
        !row.verdict.is_some_and(|v| v["failures"] == json!([])),
        "the run did not pass its check: {}",
        l.rig.stderr(run).await?
    );
    l.gh_pr(
        "story/SH-2",
        &json!({"number": 7, "state": "OPEN", "title": "t", "body": "b",
                "headRefName": "story/SH-2", "headRefOid": "x", "baseRefName": "main"}),
    )?;
    l.rig.script(&json!({}))?;
    Ok((refiner, run))
}

// AC: TU-05.4
#[tokio::test]
async fn an_implementer_loom_could_not_judge_is_judged_later_and_keeps_its_pull_request() -> Res<()>
{
    let l = Loop::new().await?;
    refined(&l).await?;
    l.rig.fail_views(1000)?;
    let unjudged = step(&l, start(l.story(), Role::Implementer, 1)).await;
    assert!(
        matches!(unjudged, Err(StepError::Driver(_))),
        "{unjudged:?}"
    );
    let run = l.last_run(&l.story()).await?;
    let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
    assert_eq!(row.stop_cause, Some(StopCause::Completed));
    assert!(row.verdict.is_none() && row.closed_at.is_none());
    l.rig.fail_views(0)?;

    let rec = Reconciler::new(
        l.deps.clone(),
        l.rig.db.pool(),
        ReconcilerConfig {
            poll_interval: std::time::Duration::from_secs(3600),
            max_runs: 1,
            shutdown_grace: std::time::Duration::from_secs(60),
        },
        no_sweep(),
    );
    let steps = rec.pass(PollSource::Fresh).await?;
    rec.idle().await;

    let settle = Step::Settle {
        item: l.story(),
        run,
    };
    assert!(steps.contains(&settle), "{steps:?}");
    assert_eq!(l.runs(&l.story()).await?.len(), 2, "no second implementer");
    assert_eq!(l.gh_calls_of("pr close")?.len(), 0);
    rec.pass(PollSource::Fresh).await?;
    rec.idle().await;
    assert_eq!(l.state(&l.story()).await?, "in-review");
    l.finish().await
}

// Its worker may still write into the clone, and a closed run has nothing to settle.
// AC: TU-05.4
#[tokio::test]
async fn a_run_that_has_not_ended_or_is_closed_is_not_settled() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    l.rig.script(&failing())?;
    step(&l, start(l.story(), Role::Refiner, 1)).await?;
    let run = l.last_run(&l.story()).await?;
    let settle = |run| Step::Settle {
        item: l.story(),
        run,
    };
    let before = l.deps.stores.runs.get(run).await?;
    assert!(before.as_ref().is_some_and(|r| r.closed_at.is_some()));

    step(&l, settle(run)).await?;

    assert_eq!(
        l.deps.stores.runs.get(run).await?,
        before,
        "nothing changed"
    );
    let unknown = step(&l, settle(RunId::new())).await;
    assert!(matches!(unknown, Err(StepError::Run { .. })), "{unknown:?}");
    sqlx::query("update runs set ended_at = null, closed_at = null")
        .execute(l.rig.db.pool())
        .await?;
    let open = step(&l, settle(run)).await;
    assert!(
        matches!(&open, Err(StepError::Run { reason, .. }) if reason.contains("not ended")),
        "{open:?}"
    );
    l.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn an_implementer_retry_closes_the_old_pull_request_and_starts_at_the_refined_commit()
-> Res<()> {
    let l = Loop::new().await?;
    let (refiner, failed) = failed_implementer(&l).await?;
    let refined_head = l
        .deps
        .stores
        .runs
        .get(refiner)
        .await?
        .and_then(|r| r.head_commit)
        .ok_or("no refined commit")?;
    let component = l.rig.world.component.clone();
    let pushed = tip(&component, "story/SH-2");
    assert_ne!(pushed, refined_head, "the failed attempt pushed its work");

    step(
        &l,
        Step::Retry {
            item: l.story(),
            role: Role::Implementer,
            failed,
        },
    )
    .await?;

    // The old pull request is closed with a comment that names the run.
    let closes = l.gh_calls_of("pr close")?;
    assert_eq!(closes.len(), 1, "{closes:?}");
    assert_eq!(
        closes[0][..5],
        ["pr", "close", "7", "--repo", COMPONENT_SLUG]
    );
    let comment = l.comments()?.remove(0);
    assert!(comment.contains(&failed.to_string()), "{comment}");
    assert!(!comment.contains("  "), "{comment}");
    // The new attempt began at the refined commit, in a new run.
    let runs = l.runs(&l.story()).await?;
    let second = runs.last().ok_or("no run")?;
    assert_eq!((second.attempt, second.role), (2, Role::Implementer));
    assert_ne!(second.id, failed);
    assert_eq!(second.base_commit, refined_head);
    assert_eq!(l.state(&l.story()).await?, "implementing");
    l.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_story_branch_with_a_commit_no_run_made_is_not_overwritten() -> Res<()> {
    let l = Loop::new().await?;
    let (_, failed) = failed_implementer(&l).await?;
    let component = l.rig.world.component.clone();
    // Somebody else pushes to the story branch.
    let other = l.rig.world.file("other");
    git(
        l.rig.world.tmp.path(),
        &["clone", "-q", &component.display().to_string(), "other"],
    )?;
    git(&other, &["checkout", "-q", "story/SH-2"])?;
    fs::write(other.join("by-hand.txt"), "mine")?;
    git(&other, &["add", "."])?;
    git(&other, &["commit", "-q", "-m", "by hand"])?;
    git(&other, &["push", "-q", "origin", "story/SH-2"])?;
    let foreign = tip(&component, "story/SH-2");

    step(
        &l,
        Step::Retry {
            item: l.story(),
            role: Role::Implementer,
            failed,
        },
    )
    .await?;

    assert_eq!(tip(&component, "story/SH-2"), foreign, "not overwritten");
    assert_eq!(l.state(&l.story()).await?, "blocked");
    let Cause::Blocked { run, note } = l.cause(&l.story()).await? else {
        return Err("not a block".into());
    };
    assert_eq!(run, Some(failed));
    assert!(note.contains("no run of Loom made"), "{note}");
    assert_eq!(l.runs(&l.story()).await?.len(), 2, "no new run started");
    l.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_lease_that_fails_blocks_the_story_and_overwrites_nothing() -> Res<()> {
    let mut l = Loop::new().await?;
    let (_, failed) = failed_implementer(&l).await?;
    let component = l.rig.world.component.clone();
    // A commit on top of the branch, made now and pushed while Loom resets the branch: after it
    // read the branch's tip and before it pushes (the seventh git call of the retry: the tip; the
    // branch's fetch into the inspection repository and the check for the commit; the same three
    // for the default branch; the push).
    let other = l.rig.world.file("racer");
    git(
        l.rig.world.tmp.path(),
        &["clone", "-q", &component.display().to_string(), "racer"],
    )?;
    git(&other, &["checkout", "-q", "story/SH-2"])?;
    fs::write(other.join("race.txt"), "moved_tip")?;
    git(&other, &["add", "."])?;
    git(&other, &["commit", "-q", "-m", "race"])?;
    let moved_tip = git(&other, &["rev-parse", "HEAD"])?;
    let calls = Arc::new(AtomicUsize::new(0));
    let armed = Arc::new(AtomicBool::new(false));
    let (count, flag, racer) = (Arc::clone(&calls), Arc::clone(&armed), other.clone());
    l.deps.component_remote = Remote::with_token_var("T").with_env_source(move |_| {
        if flag.load(Ordering::SeqCst) && count.fetch_add(1, Ordering::SeqCst) == 6 {
            let _ = git(&racer, &["push", "-q", "origin", "story/SH-2"]);
        }
        Some("token".into())
    });
    armed.store(true, Ordering::SeqCst);

    step(
        &l,
        Step::Retry {
            item: l.story(),
            role: Role::Implementer,
            failed,
        },
    )
    .await?;

    assert_eq!(tip(&component, "story/SH-2"), moved_tip, "not overwritten");
    assert_eq!(l.state(&l.story()).await?, "blocked");
    let Cause::Blocked { note, .. } = l.cause(&l.story()).await? else {
        return Err("not a block".into());
    };
    assert!(note.contains("moved while Loom reset it"), "{note}");
    l.finish().await
}

#[tokio::test]
async fn a_lease_refuses_a_branch_that_moved_and_a_missing_token_is_an_error() -> Res<()> {
    let l = Loop::new().await?;
    let component = l.rig.world.component.clone();
    let url = component.display().to_string();
    let remote = Remote::ambient();
    let old = tip(&component, "main");
    let inspection = l.deps.driver.inspection(COMPONENT_SLUG).await?;
    remote.fetch_into(&inspection, &url, "main", &old).await?;
    // The branch moves on after the inspection repository saw it.
    let other = l.rig.world.file("mover");
    git(l.rig.world.tmp.path(), &["clone", "-q", &url, "mover"])?;
    fs::write(other.join("n.txt"), "n")?;
    git(&other, &["add", "."])?;
    git(&other, &["commit", "-q", "-m", "n"])?;
    git(&other, &["push", "-q", "origin", "main"])?;

    let refused = remote
        .force_branch(&inspection, &url, "main", Some(&old), &old)
        .await;

    assert!(
        matches!(&refused, Err(StepError::StaleBranch { branch, .. }) if branch == "main"),
        "{refused:?}"
    );
    assert_eq!(remote.tip(&url, "nope").await?, None);
    let unset = Remote::with_token_var("LOOM_TEST_UNSET").with_env_source(|_| None);
    assert!(matches!(
        unset.tip(&url, "main").await,
        Err(StepError::MissingToken { .. })
    ));
    assert!(remote.tip("--evil", "main").await.is_err());
    l.finish().await
}

#[tokio::test]
async fn a_run_that_cannot_start_leaves_no_run_and_no_directory() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let to = [
        Target::Story(StoryState::Refining),
        Target::Story(StoryState::Refined),
        Target::Story(StoryState::Implementing),
        Target::Story(StoryState::InReview),
    ];
    l.seed(&l.story(), &to).await?;

    // A story in review cannot go back to `refining`: the move refuses and the run never starts.
    let refused = step(&l, start(l.story(), Role::Refiner, 1)).await;

    assert!(matches!(refused, Err(StepError::Driver(_))), "{refused:?}");
    assert_eq!(l.state(&l.story()).await?, "in-review");
    assert_eq!(l.runs(&l.story()).await?.len(), 0);
    assert_eq!(l.deps.stores.runs.open().await?.len(), 0);
    let runs_dir = l.rig.world.data.join("runs");
    let left = fs::read_dir(&runs_dir).map_or(0, Iterator::count);
    assert_eq!(left, 0, "no run directory is left");
    l.finish().await
}

#[tokio::test]
async fn a_finish_of_a_run_that_neither_passed_nor_escalated_is_refused() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    l.rig.script(&failing())?;
    step(&l, start(l.story(), Role::Refiner, 1)).await?;
    let run = l.last_run(&l.story()).await?;
    let finish = |run| Step::Finish {
        item: l.story(),
        run,
    };

    let failed = step(&l, finish(run)).await;
    let unknown = step(&l, finish(RunId::new())).await;

    assert!(matches!(failed, Err(StepError::Run { .. })), "{failed:?}");
    assert!(matches!(unknown, Err(StepError::Run { .. })), "{unknown:?}");
    assert_eq!(l.state(&l.story()).await?, "refining");
    l.finish().await
}

#[tokio::test]
async fn a_refiner_whose_clone_is_lost_is_interrupted_and_uses_no_retry() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    step(&l, start(l.story(), Role::Refiner, 1)).await?;
    let run = l.last_run(&l.story()).await?;
    l.rig.lose(run);

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    // Loom's own restart is not the story's failure (R-e): the run is uncounted, the story stays
    // where it is and the next pass starts the refiner again.
    assert_eq!(l.state(&l.story()).await?, "refining");
    let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
    // Marked, not rewritten: the run's own end and verdict stay.
    assert!(row.interrupted_at.is_some());
    assert_eq!(row.stop_cause, Some(loom_core::run::StopCause::Completed));
    assert!(row.verdict.is_some() && row.closed_at.is_some());
    assert!(!has_branch(&l.rig.world.component, "story/SH-2"));
    l.finish().await
}

// A failing push or `gh` leaves the state unmoved and the run uncounted; the next pass retries
// (plan Review Focus 5).
#[tokio::test]
async fn a_failing_push_leaves_the_story_where_it_is_and_the_next_try_pushes() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    step(&l, start(l.story(), Role::Refiner, 1)).await?;
    let run = l.last_run(&l.story()).await?;
    let component = l.rig.world.component.clone();
    let away = l.rig.world.file("component-away.git");
    fs::rename(&component, &away)?;
    let finish = Step::Finish {
        item: l.story(),
        run,
    };

    let failed = step(&l, finish.clone()).await;

    assert!(matches!(failed, Err(StepError::Git(_))), "{failed:?}");
    assert_eq!(l.state(&l.story()).await?, "refining");
    assert!(
        l.rig.captured(run).await?.is_some(),
        "the capture is kept for the retry"
    );
    assert_eq!(
        l.runs(&l.story()).await?.len(),
        1,
        "no run was started or counted"
    );
    fs::rename(&away, &component)?;
    step(&l, finish).await?;
    assert_eq!(l.state(&l.story()).await?, "refined");
    l.finish().await
}

#[tokio::test]
async fn a_failing_gh_leaves_the_story_in_implementing_and_the_next_try_completes_it() -> Res<()> {
    let mut l = Loop::new().await?;
    refined(&l).await?;
    let run = implemented(&l).await?;
    let good = l.deps.gh.clone();
    l.deps.gh = good.clone().with_env("FAKE_GH_FAIL", "1");
    let finish = Step::Finish {
        item: l.story(),
        run,
    };

    let failed = step(&l, finish.clone()).await;

    assert!(matches!(failed, Err(StepError::Github(_))), "{failed:?}");
    assert_eq!(l.state(&l.story()).await?, "implementing");
    assert_eq!(
        l.runs(&l.story()).await?.len(),
        2,
        "no run was started or counted"
    );
    // The token never reaches the error: the fake prints it on stderr, `Gh` scrubs it.
    assert!(!format!("{failed:?}").contains("token"), "{failed:?}");
    l.deps.gh = good;
    step(&l, finish).await?;
    assert_eq!(l.state(&l.story()).await?, "in-review");
    l.finish().await
}

#[tokio::test]
async fn a_finished_implementer_without_a_pull_request_is_an_error_that_moves_nothing() -> Res<()> {
    let l = Loop::new().await?;
    refined(&l).await?;
    // The verdict is stored as passed, but GitHub shows no pull request for the branch.
    let run = implemented(&l).await?;
    fs::write(l.rig.world.file("gh-state.json"), "{}")?;

    let none = step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await;

    assert!(
        matches!(none, Err(StepError::NoPullRequest { .. })),
        "{none:?}"
    );
    assert_eq!(l.state(&l.story()).await?, "implementing");
    l.finish().await
}

#[tokio::test]
async fn polling_a_story_pull_request_records_its_state() -> Res<()> {
    let l = Loop::new().await?;
    refined(&l).await?;
    let run = implemented(&l).await?;
    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;
    let stored = || async {
        Ok::<_, Box<dyn std::error::Error>>(
            l.deps
                .stores
                .runs
                .pr_for(COMPONENT_SLUG, 42)
                .await?
                .ok_or("no pull request")?
                .state,
        )
    };
    let poll = Step::PollPr {
        item: l.story(),
        pr: 42,
    };
    let pr = |state: &str| {
        json!({"number": 42, "state": state, "title": "t", "body": "b",
               "headRefName": "story/SH-2", "headRefOid": "h", "baseRefName": "main"})
    };

    l.gh_pr("42", &pr("MERGED"))?;
    step(&l, poll.clone()).await?;
    assert_eq!(stored().await?, PrState::Merged);
    l.gh_pr("42", &pr("CLOSED"))?;
    step(&l, poll.clone()).await?;
    assert_eq!(stored().await?, PrState::Closed);
    l.gh_pr("42", &pr("OPEN"))?;
    step(&l, poll).await?;
    assert_eq!(stored().await?, PrState::Open);

    // A pull request the story does not have is an error.
    let other = step(
        &l,
        Step::PollPr {
            item: l.story(),
            pr: 9,
        },
    )
    .await;
    assert!(
        matches!(other, Err(StepError::NoPullRequest { .. })),
        "{other:?}"
    );
    l.finish().await
}

#[tokio::test]
async fn a_move_step_moves_once_and_a_second_try_is_a_no_op() -> Res<()> {
    let l = Loop::new().await?;
    refined(&l).await?;
    let to = [
        Target::Story(StoryState::Implementing),
        Target::Story(StoryState::InReview),
    ];
    l.seed(&l.story(), &to).await?;
    let merged = Step::Move {
        item: l.story(),
        to: Target::Story(StoryState::Merged),
        cause: Cause::PrMerged {
            pr: 42,
            commit: None,
        },
    };

    step(&l, merged.clone()).await?;
    step(&l, merged).await?;

    assert_eq!(l.state(&l.story()).await?, "merged");
    assert_eq!(
        l.cause(&l.story()).await?,
        Cause::PrMerged {
            pr: 42,
            commit: None
        }
    );
    let moves = l
        .deps
        .stores
        .state
        .events("shop", ItemKind::Story, STORY)
        .await?;
    assert_eq!(moves.len(), 6);
    l.finish().await
}

#[tokio::test]
async fn an_epic_intake_moves_it_to_intake_and_records_the_verdict_on_its_content() -> Res<()> {
    let l = Loop::new().await?;
    let epic = l.epic();

    step(&l, Step::IntakeEpic { epic: epic.clone() }).await?;

    assert_eq!(l.state(&epic).await?, "intake");
    assert!(matches!(
        l.cause(&epic).await?,
        Cause::EpicSeen { commit: Some(_) }
    ));
    let poll = l.deps.poller.poll().await?;
    let hash = poll
        .items
        .iter()
        .find(|p| p.item.key == EPIC)
        .map(|p| p.hash.clone())
        .ok_or("no epic")?;
    let stored = l
        .deps
        .stores
        .verdicts
        .intake("shop", ItemKind::Epic, EPIC, &hash)
        .await?
        .ok_or("no verdict")?;
    assert_eq!(stored.verdict, IntakeVerdict::Accepted);
    assert_eq!(l.deps.stores.seen.get("shop", EPIC).await?, Some(hash));
    // An epic that is active and changed goes back to intake, with a cause that says so.
    l.seed(&epic, &[Target::Epic(EpicState::Active)]).await?;
    step(&l, Step::IntakeEpic { epic: epic.clone() }).await?;
    assert_eq!(l.state(&epic).await?, "intake");
    assert!(matches!(l.cause(&epic).await?, Cause::EpicChanged { .. }));
    l.finish().await
}

#[tokio::test]
async fn a_story_intake_records_the_verdict_and_marks_the_content_seen() -> Res<()> {
    let l = Loop::new().await?;
    let wish = ItemRef {
        project: "shop".into(),
        kind: ItemKind::Story,
        key: "SH-5".into(),
        component: "web".into(),
        epic: None,
    };

    step(
        &l,
        Step::IntakeStory {
            story: wish.clone(),
        },
    )
    .await?;

    assert_eq!(
        l.state(&wish).await?,
        "none",
        "intake does not queue the story"
    );
    let hash = l
        .deps
        .stores
        .seen
        .get("shop", "SH-5")
        .await?
        .ok_or("not seen")?;
    let stored = l
        .deps
        .stores
        .verdicts
        .intake("shop", ItemKind::Story, "SH-5", &hash)
        .await?
        .ok_or("no verdict")?;
    assert_eq!(stored.verdict, IntakeVerdict::Accepted);
    // An item that is not in the planning repo cannot be taken in.
    let gone = ItemRef {
        key: "SH-99".into(),
        ..wish
    };
    let missing = step(&l, Step::IntakeStory { story: gone }).await;
    assert!(
        matches!(missing, Err(StepError::ItemGone { .. })),
        "{missing:?}"
    );
    l.finish().await
}

#[tokio::test]
async fn an_unavailable_decider_records_no_verdict_and_marks_nothing_seen() -> Res<()> {
    let l = Loop::with(Arc::new(Custom {
        intake_down: true,
        ..Custom::default()
    }))
    .await?;
    let wish = ItemRef {
        project: "shop".into(),
        kind: ItemKind::Story,
        key: "SH-5".into(),
        component: "web".into(),
        epic: None,
    };

    let down = step(&l, Step::IntakeStory { story: wish }).await;
    let epic_down = step(&l, Step::IntakeEpic { epic: l.epic() }).await;

    assert!(matches!(down, Err(StepError::Decider(_))), "{down:?}");
    assert!(
        matches!(epic_down, Err(StepError::Decider(_))),
        "{epic_down:?}"
    );
    assert_eq!(l.deps.stores.seen.get("shop", "SH-5").await?, None);
    assert_eq!(l.deps.stores.seen.get("shop", EPIC).await?, None);
    l.finish().await
}

/// The slicer run on the epic, to its end; its id.
async fn sliced(l: &Loop) -> Res<RunId> {
    l.slicing().await?;
    step(l, start(l.epic(), Role::Slicer, 1)).await?;
    let run = l.last_run(&l.epic()).await?;
    let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
    assert!(
        row.verdict
            .as_ref()
            .is_some_and(|v| v["failures"] == json!([])),
        "the slicer did not pass: {:?} {:?}",
        row.stop_cause,
        row.verdict
    );
    Ok(run)
}

/// Finishes the slicer run `run`: the slicing pull request is opened, and `gh` knows it as open.
async fn finished(l: &Loop, run: RunId) -> Result<(), StepError> {
    let finish = Step::Finish {
        item: l.epic(),
        run,
    };
    step(l, finish).await?;
    let head = tip(&l.rig.world.planning_remote, "loom/slice-SH-1");
    l.gh_pr(
        "42",
        &json!({"number": 42, "state": "OPEN", "title": "t", "body": "b",
                "headRefName": "loom/slice-SH-1", "headRefOid": head, "baseRefName": "main"}),
    )
    .map_err(|e| StepError::Plan(e.to_string()))
}

// AC: TU-05.6
#[tokio::test]
async fn a_slicing_is_keyed_checked_committed_pushed_and_opened_as_a_pull_request() -> Res<()> {
    let l = Loop::new().await?;
    // An older draft of the epic without a key: the slicer check leaves it to `loom plan check`
    // (it is not new, and paused), and the finish gives it its key (how the commit keeps bytes and
    // modes, H11, is proven on the inspection repository itself). The fake slicer keys every story
    // it finds, so it writes no story here, and the draft is left to Loom.
    l.rig.script(&json!({"skip": ["stories", "commit"]}))?;
    let draft = format!("{EPIC_FOLDER}/tickets/story-third.md");
    l.commit_to_planning(&[(
        &draft,
            "---\ntype: story\ntitle: \"the third slice\"\nparent: epic-cart\ncovers: [\"R1\"]\nloom: paused\n---\n\n\
             # The third slice\n\n## Requirements\n\n1. **It works**\n   \
             **Given** a cart\n   **When** a third\n   **Then** the total follows\n",
    )])?;
    let run = sliced(&l).await?;
    let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
    let folder = row.inputs.brief.epic.clone().ok_or("no epic")?;
    assert_eq!(folder, EPIC_FOLDER);
    let remote = l.rig.world.planning_remote.clone();
    assert!(!has_branch(&remote, "loom/slice-SH-1"));
    assert!(!l.run_dir(run).exists(), "the clone went with the capture");

    finished(&l, run).await?;

    // The branch is on the planning remote, with Loom's commit for what was left (R-o).
    assert!(has_branch(&remote, "loom/slice-SH-1"));
    let message = git(&remote, &["log", "-1", "--format=%B", "loom/slice-SH-1"])?;
    assert!(
        message.starts_with("feat: slice epic SH-1 into stories"),
        "{message}"
    );
    assert!(message.contains(&format!("Loom-Run: {run}")), "{message}");
    let author = git(
        &remote,
        &["log", "-1", "--format=%an <%ae>", "loom/slice-SH-1"],
    )?;
    assert_eq!(author, "Loom Test <loom@example.test>");
    let third = git(&remote, &["show", &format!("loom/slice-SH-1:{draft}")])?;
    assert!(third.contains("key: SH-"), "{third}");
    // Loom's commit sits on the run's head and only adds the key.
    let parent = git(&remote, &["rev-parse", "loom/slice-SH-1^"])?;
    assert_eq!(parent, row.head_commit.clone().ok_or("no head")?);
    // Only the epic's `tickets/` folder differs from the planning repo's branch.
    let changed = git(&remote, &["diff", "--name-only", "main", "loom/slice-SH-1"])?;
    assert!(
        changed
            .lines()
            .all(|f| f.starts_with(&format!("{folder}/tickets/"))),
        "{changed}"
    );
    // The pull request is open and recorded under the epic, by the slicer's run.
    let creates = l.gh_calls_of("pr create")?;
    assert_eq!(creates.len(), 1, "{creates:?}");
    let call = &creates[0];
    for pair in [["--base", "main"], ["--head", "loom/slice-SH-1"]] {
        assert!(call.windows(2).any(|w| w == pair), "{pair:?} in {call:?}");
    }
    let prs = l
        .deps
        .stores
        .runs
        .prs_of("shop", ItemKind::Epic, EPIC)
        .await?;
    assert_eq!(prs.len(), 1);
    assert_eq!(
        (prs[0].repo.as_str(), prs[0].number, prs[0].run),
        (PLANNING_SLUG, 42, run)
    );
    assert!(
        l.rig.captured(run).await?.is_none(),
        "the capture is removed"
    );
    l.finish().await
}

// AC: TU-05.6
#[tokio::test]
async fn an_approved_slicing_is_merged_by_loom_and_its_commits_are_loom_s_own() -> Res<()> {
    let l = Loop::new().await?;
    let run = sliced(&l).await?;
    finished(&l, run).await?;
    let review = Step::ReviewSlicing {
        epic: l.epic(),
        pr: 42,
    };

    step(&l, review).await?;

    let verdicts = &l.deps.stores.verdicts;
    let stored = verdicts
        .slicing(PLANNING_SLUG, 42)
        .await?
        .ok_or("no verdict")?;
    assert_eq!(stored.verdict, SlicingVerdict::Approved);
    assert_eq!(l.gh_calls_of("pr close")?.len(), 0);
    let head = tip(&l.rig.world.planning_remote, "loom/slice-SH-1");
    l.gh_pr(
        "42",
        &json!({"number": 42, "state": "OPEN", "title": "t", "body": "b",
                "headRefName": "loom/slice-SH-1", "headRefOid": head,
                "baseRefName": "main", "mergeCommit": {"oid": "mergesha"}}),
    )?;

    step(
        &l,
        Step::MergeSlicing {
            epic: l.epic(),
            pr: 42,
        },
    )
    .await?;

    let merges = l.gh_calls_of("pr merge")?;
    assert_eq!(merges.len(), 1, "{merges:?}");
    assert_eq!(
        merges[0],
        [
            "pr",
            "merge",
            "42",
            "--repo",
            PLANNING_SLUG,
            "--squash",
            "--match-head-commit",
            &head
        ]
    );
    assert_eq!(
        verdicts.slicing_merges(PLANNING_SLUG).await?,
        [head.as_str(), "mergesha"]
    );
    let state = l
        .deps
        .stores
        .runs
        .pr_for(PLANNING_SLUG, 42)
        .await?
        .ok_or("no pr")?
        .state;
    assert_eq!(state, PrState::Merged);
    // Merged already: a second try records again and does not merge again.
    l.gh_pr(
        "42",
        &json!({"number": 42, "state": "MERGED", "title": "t", "body": "b",
                "headRefName": "loom/slice-SH-1", "headRefOid": head,
                "baseRefName": "main", "mergeCommit": {"oid": "mergesha"}}),
    )?;
    step(
        &l,
        Step::MergeSlicing {
            epic: l.epic(),
            pr: 42,
        },
    )
    .await?;
    assert_eq!(l.gh_calls_of("pr merge")?.len(), 1);
    // The reconciler then moves the epic to `active`, once.
    let active = Step::Move {
        item: l.epic(),
        to: Target::Epic(EpicState::Active),
        cause: Cause::SlicingMerged { pr: 42 },
    };
    step(&l, active.clone()).await?;
    step(&l, active).await?;
    assert_eq!(l.state(&l.epic()).await?, "active");
    l.finish().await
}

// AC: TU-05.6
#[tokio::test]
async fn with_review_nothing_merges_until_the_remote_shows_janns_merge_and_it_is_recorded()
-> Res<()> {
    let l = Loop::new().await?;
    let run = sliced(&l).await?;
    finished(&l, run).await?;
    step(
        &l,
        Step::ReviewSlicing {
            epic: l.epic(),
            pr: 42,
        },
    )
    .await?;
    // Loom does not merge: no `merge` call was made and no merge is recorded.
    assert_eq!(l.gh_calls_of("pr merge")?.len(), 0);
    assert_eq!(
        l.deps
            .stores
            .verdicts
            .slicing_merges(PLANNING_SLUG)
            .await?
            .len(),
        0
    );
    assert_eq!(l.state(&l.epic()).await?, "slicing");
    let pr = |state: &str| {
        json!({"number": 42, "state": state, "title": "t", "body": "b",
               "headRefName": "loom/slice-SH-1", "headRefOid": "jannhead",
               "baseRefName": "main", "mergeCommit": {"oid": "jannmerge"}})
    };
    let poll = Step::PollPr {
        item: l.epic(),
        pr: 42,
    };

    l.gh_pr("42", &pr("OPEN"))?;
    step(&l, poll.clone()).await?;
    assert_eq!(
        l.deps
            .stores
            .verdicts
            .slicing_merges(PLANNING_SLUG)
            .await?
            .len(),
        0
    );

    // Jann merges: the merge commit and the head are both Loom's own slicing merges (Ruling 11),
    // so neither brings the epic back to intake.
    l.gh_pr("42", &pr("MERGED"))?;
    step(&l, poll).await?;

    assert_eq!(
        l.deps.stores.verdicts.slicing_merges(PLANNING_SLUG).await?,
        ["jannhead", "jannmerge"]
    );
    let stored = l
        .deps
        .stores
        .runs
        .pr_for(PLANNING_SLUG, 42)
        .await?
        .ok_or("no pr")?;
    assert_eq!(stored.state, PrState::Merged);
    l.finish().await
}

#[tokio::test]
async fn a_slicing_pull_request_merged_before_any_review_counts_as_approved() -> Res<()> {
    let l = Loop::new().await?;
    let run = sliced(&l).await?;
    finished(&l, run).await?;
    l.gh_pr(
        "42",
        &json!({"number": 42, "state": "MERGED", "title": "t", "body": "b",
                "headRefName": "loom/slice-SH-1", "headRefOid": "h",
                "baseRefName": "main", "mergeCommit": {"oid": "m"}}),
    )?;

    step(
        &l,
        Step::PollPr {
            item: l.epic(),
            pr: 42,
        },
    )
    .await?;

    let stored = l
        .deps
        .stores
        .verdicts
        .slicing(PLANNING_SLUG, 42)
        .await?
        .ok_or("no verdict")?;
    assert_eq!(stored.verdict, SlicingVerdict::Approved);
    assert_eq!(stored.merge_commit(), Some("m"));
    // A merged pull request with no merge commit is an error, not a record.
    l.gh_pr(
        "42",
        &json!({"number": 42, "state": "MERGED", "title": "t", "body": "b",
                "headRefName": "loom/slice-SH-1", "headRefOid": "h", "baseRefName": "main"}),
    )?;
    let none = step(
        &l,
        Step::MergeSlicing {
            epic: l.epic(),
            pr: 42,
        },
    )
    .await;
    assert!(matches!(none, Err(StepError::NotMerged { .. })), "{none:?}");
    l.finish().await
}

// AC: TU-05.6
#[tokio::test]
async fn a_returned_slicing_is_closed_with_the_reasons_and_sliced_again_from_a_clean_branch()
-> Res<()> {
    let l = Loop::with(Arc::new(Custom {
        slicing: Some(SlicingVerdict::Returned {
            reasons: vec!["too coarse".into(), "no tests".into()],
        }),
        ..Custom::default()
    }))
    .await?;
    let first = sliced(&l).await?;
    finished(&l, first).await?;
    let remote = l.rig.world.planning_remote.clone();
    assert!(has_branch(&remote, "loom/slice-SH-1"));

    step(
        &l,
        Step::ReviewSlicing {
            epic: l.epic(),
            pr: 42,
        },
    )
    .await?;

    let closes = l.gh_calls_of("pr close")?;
    assert_eq!(closes.len(), 1, "{closes:?}");
    let comments = l.comments()?;
    let comment = comments.first().ok_or("no comment")?;
    assert!(comment.contains("too coarse; no tests"), "{comment}");
    let state = l
        .deps
        .stores
        .runs
        .pr_for(PLANNING_SLUG, 42)
        .await?
        .ok_or("no pr")?
        .state;
    assert_eq!(state, PrState::Closed);
    let stored = l
        .deps
        .stores
        .verdicts
        .slicing(PLANNING_SLUG, 42)
        .await?
        .ok_or("none")?;
    assert!(matches!(stored.verdict, SlicingVerdict::Returned { .. }));

    // The retry removes the branch, so the second slicer starts from the planning repo's branch.
    step(
        &l,
        Step::Retry {
            item: l.epic(),
            role: Role::Slicer,
            failed: first,
        },
    )
    .await?;

    assert!(!has_branch(&remote, "loom/slice-SH-1"));
    let runs = l.runs(&l.epic()).await?;
    assert_eq!(runs.len(), 2);
    assert_eq!(runs[1].attempt, 2);
    assert_eq!(runs[1].base_commit, tip(&remote, "main"));
    l.finish().await
}

#[tokio::test]
async fn a_slicing_that_changed_files_outside_the_epic_s_tickets_blocks_the_epic() -> Res<()> {
    let l = Loop::new().await?;
    l.rig
        .script(&json!({"commit_files": {"README.md": "changed by the slicer\n"}}))?;
    let run = sliced(&l).await?;

    finished(&l, run).await?;

    // H4: the push is refused before git pushes anything, and the block names the path.
    assert_eq!(l.state(&l.epic()).await?, "blocked");
    let Cause::Blocked { note, .. } = l.cause(&l.epic()).await? else {
        return Err("not a block".into());
    };
    assert!(
        note.contains("outside") && note.contains("README.md") && note.contains("tickets/"),
        "{note}"
    );
    assert!(!has_branch(&l.rig.world.planning_remote, "loom/slice-SH-1"));
    assert!(
        l.rig.captured(run).await?.is_none(),
        "the capture is removed"
    );
    l.finish().await
}

/// Runs the slicer and stores a passed verdict of it, whatever its own check would say.
async fn taken_as_passed(l: &Loop) -> Res<RunId> {
    l.lose_verdicts(true).await?;
    let unjudged = step(l, start(l.epic(), Role::Slicer, 1)).await;
    assert!(unjudged.is_err(), "its verdict is not stored");
    l.lose_verdicts(false).await?;
    let run = l.last_run(&l.epic()).await?;
    let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
    assert!(row.captured_at.is_some(), "only its verdict is missing");
    let passed = json!({"failures": [], "notes": []});
    l.deps.stores.runs.set_verdict(run, &passed).await?;
    Ok(run)
}

#[tokio::test]
async fn a_slicing_whose_plan_check_fails_blocks_the_epic() -> Res<()> {
    let l = Loop::new().await?;
    l.slicing().await?;
    // A story whose front matter is broken makes `loom plan check` fail. The slicer's own check
    // fails on it too, so the verdict is set to passed here, to reach the finish's check.
    let broken = format!("{EPIC_FOLDER}/tickets/story-broken.md");
    l.rig
        .script(&json!({"commit_files": {broken: "---\ntype: [\n---\n"}}))?;
    let run = taken_as_passed(&l).await?;

    finished(&l, run).await?;

    assert_eq!(l.state(&l.epic()).await?, "blocked");
    let Cause::Blocked { note, .. } = l.cause(&l.epic()).await? else {
        return Err("not a block".into());
    };
    assert!(note.contains("plan check"), "{note}");
    assert!(!has_branch(&l.rig.world.planning_remote, "loom/slice-SH-1"));
    l.finish().await
}

// H5: a snapshot whose files are bigger than the export's cap (here a small bundle of a big,
// compressible file) is neither read as a planning tree by the verdict nor exported by the finish.
// AC: TU-05.6
#[tokio::test]
async fn a_slicing_too_big_to_export_fails_its_check_and_blocks_its_finish() -> Res<()> {
    let limits = loom_run::capture::CaptureLimits {
        max_bundle_bytes: 200_000,
        ..loom_run::capture::CaptureLimits::default()
    };
    let mut l = Loop::limited(limits).await?;
    l.slicing().await?;
    l.rig
        .script(&json!({"commit_files": {"big.txt": "a".repeat(1_000_000)}}))?;
    let result = l.rig.run(l.rig.world.slicing_plan()).await?;
    let report = result.report.clone().ok_or("no verdict")?;
    assert!(
        report
            .failures
            .iter()
            .any(|f| f.what.contains("planning tree") && f.what.contains("too large")),
        "{report:?}"
    );
    // One that passed under wider caps: after a restart with these, the finish refuses the export the
    // same way.
    l.restart(loom_run::capture::CaptureLimits::default());
    let result = l.rig.run(l.rig.world.slicing_plan()).await?;
    assert!(result.passed(), "{:?}", result.report);
    l.restart(limits);

    finished(&l, result.run).await?;

    assert_eq!(l.state(&l.epic()).await?, "blocked");
    let Cause::Blocked { note, .. } = l.cause(&l.epic()).await? else {
        return Err("not a block".into());
    };
    assert!(note.contains("too large"), "{note}");
    assert!(!has_branch(&l.rig.world.planning_remote, "loom/slice-SH-1"));
    l.finish().await
}

// The verdict wrote the same snapshot out before, so a finish that runs out of time for it is a slow
// host: tried again, never a block. At the verdict it is the worker's tree that takes too long (R-am).
// AC: TU-05.4, TU-05.6
#[tokio::test]
async fn an_export_past_its_time_fails_the_verdict_and_never_blocks_the_finish() -> Res<()> {
    let limits = loom_run::capture::CaptureLimits::default();
    let no_time = loom_run::capture::CaptureLimits {
        export_time: std::time::Duration::ZERO,
        ..limits
    };
    let mut l = Loop::limited(no_time).await?;
    l.slicing().await?;
    let slow = l.rig.run(l.rig.world.slicing_plan()).await?;
    let report = slow.report.ok_or("no verdict")?;
    assert!(
        matches!(report.failures.as_slice(), [one] if one.what.contains("did not end within")),
        "{report:?}"
    );
    l.restart(limits);
    let passed = l.rig.run(l.rig.world.slicing_plan()).await?;
    assert!(passed.passed(), "{:?}", passed.report);

    l.restart(no_time);
    let late = finished(&l, passed.run).await;

    assert!(
        matches!(&late, Err(StepError::Inspect(e)) if e.to_string().contains("did not end within")),
        "{late:?}"
    );
    assert_eq!(l.state(&l.epic()).await?, "slicing");
    l.restart(limits);
    finished(&l, passed.run).await?;
    assert!(has_branch(&l.rig.world.planning_remote, "loom/slice-SH-1"));
    assert_eq!(l.state(&l.epic()).await?, "slicing");
    l.finish().await
}

#[tokio::test]
async fn a_slicing_pull_request_that_is_already_open_is_reused_after_a_crash() -> Res<()> {
    let l = Loop::new().await?;
    let run = sliced(&l).await?;
    // The pull request was opened by an earlier try that died before recording it.
    l.gh_pr(
        "loom/slice-SH-1",
        &json!({"number": 77, "state": "OPEN", "title": "t", "body": "b",
                "headRefName": "loom/slice-SH-1", "headRefOid": "h", "baseRefName": "main"}),
    )?;

    finished(&l, run).await?;

    assert_eq!(l.gh_calls_of("pr create")?.len(), 0);
    let prs = l
        .deps
        .stores
        .runs
        .prs_of("shop", ItemKind::Epic, EPIC)
        .await?;
    assert_eq!(prs.iter().map(|p| p.number).collect::<Vec<_>>(), [77]);
    l.finish().await
}

#[tokio::test]
async fn a_failing_gh_leaves_a_pushed_slicing_without_a_recorded_pull_request() -> Res<()> {
    let mut l = Loop::new().await?;
    let run = sliced(&l).await?;
    let good = l.deps.planning_gh.clone();
    l.deps.planning_gh = good.clone().with_env("FAKE_GH_FAIL", "1");

    let failed = finished(&l, run).await;

    assert!(matches!(failed, Err(StepError::Github(_))), "{failed:?}");
    assert_eq!(l.state(&l.epic()).await?, "slicing");
    assert_eq!(
        l.deps
            .stores
            .runs
            .prs_of("shop", ItemKind::Epic, EPIC)
            .await?
            .len(),
        0
    );
    // The next try opens the pull request.
    l.deps.planning_gh = good;
    finished(&l, run).await?;
    assert_eq!(
        l.deps
            .stores
            .runs
            .prs_of("shop", ItemKind::Epic, EPIC)
            .await?
            .len(),
        1
    );
    // And a failing `gh` stops a merge before anything is recorded.
    l.deps.planning_gh = l.deps.planning_gh.clone().with_env("FAKE_GH_FAIL", "1");
    let merge = step(
        &l,
        Step::MergeSlicing {
            epic: l.epic(),
            pr: 42,
        },
    )
    .await;
    assert!(matches!(merge, Err(StepError::Github(_))), "{merge:?}");
    assert_eq!(
        l.deps
            .stores
            .verdicts
            .slicing_merges(PLANNING_SLUG)
            .await?
            .len(),
        0
    );
    l.finish().await
}

#[tokio::test]
async fn a_slicing_run_that_failed_is_retried_without_closing_or_deleting_anything() -> Res<()> {
    let l = Loop::new().await?;
    l.slicing().await?;
    l.rig.script(&failing())?;
    step(&l, start(l.epic(), Role::Slicer, 1)).await?;
    let first = l.last_run(&l.epic()).await?;
    l.rig.script(&json!({}))?;

    step(
        &l,
        Step::Retry {
            item: l.epic(),
            role: Role::Slicer,
            failed: first,
        },
    )
    .await?;

    assert_eq!(l.runs(&l.epic()).await?.len(), 2);
    assert_eq!(l.gh_calls_of("pr close")?.len(), 0);
    l.finish().await
}

#[tokio::test]
async fn a_review_of_a_pull_request_loom_did_not_open_is_an_error() -> Res<()> {
    let l = Loop::new().await?;
    l.slicing().await?;

    let none = step(
        &l,
        Step::ReviewSlicing {
            epic: l.epic(),
            pr: 5,
        },
    )
    .await;

    assert!(
        matches!(none, Err(StepError::NoPullRequest { .. })),
        "{none:?}"
    );
    l.finish().await
}

#[tokio::test]
async fn the_planning_remote_signs_in_with_a_token_that_never_shows() -> Res<()> {
    let l = Loop::new().await?;
    let remote = Remote::with_token_var("T").with_env_source(|_| Some("s3cr3t-token".into()));
    let url = l.rig.world.planning_remote.display().to_string();

    // A local remote needs no credential; git is given one anyway and ignores it.
    let tip = remote.tip(&url, "main").await?;
    let missing = remote.tip("/no/such/remote", "main").await;

    assert!(tip.is_some());
    let shown = format!("{missing:?}");
    assert!(
        missing.is_err() && !shown.contains("s3cr3t-token"),
        "{shown}"
    );
    l.finish().await
}

#[tokio::test]
async fn a_run_that_ended_before_a_restart_is_finished_like_any_other() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    l.seed(&l.story(), &[Target::Story(StoryState::Refining)])
        .await?;
    // The run was made by the driver alone, as one of an earlier Loom process.
    let result = l
        .rig
        .run(l.rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await?;
    assert_eq!(
        (&result.cause, result.escalated, result.brief.role),
        (&StopCause::Completed, false, Role::Refiner)
    );
    assert!(result.passed());

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run: result.run,
        },
    )
    .await?;

    assert_eq!(l.state(&l.story()).await?, "refined");
    assert_eq!(
        tip(&l.rig.world.component, "story/SH-2"),
        result.head.ok_or("no head")?
    );
    l.finish().await
}

#[tokio::test]
async fn a_slicing_that_ended_before_a_restart_is_finished_like_any_other() -> Res<()> {
    let l = Loop::new().await?;
    l.slicing().await?;
    let result = l.rig.run(l.rig.world.slicing_plan()).await?;
    assert!(result.passed());

    finished(&l, result.run).await?;

    let prs = l
        .deps
        .stores
        .runs
        .prs_of("shop", ItemKind::Epic, EPIC)
        .await?;
    assert_eq!(prs.len(), 1);
    l.finish().await
}

// Loom merges its own slicings and nothing else.
// AC: TU-05.6
#[tokio::test]
async fn a_pull_request_loom_did_not_open_is_not_merged() -> Res<()> {
    let l = Loop::new().await?;
    l.slicing().await?;
    l.gh_pr(
        "5",
        &json!({"number": 5, "state": "OPEN", "title": "t", "body": "b",
                "headRefName": "loom/slice-SH-1", "headRefOid": "h", "baseRefName": "main"}),
    )?;

    let refused = step(
        &l,
        Step::MergeSlicing {
            epic: l.epic(),
            pr: 5,
        },
    )
    .await;

    assert!(
        matches!(&refused, Err(StepError::NoPullRequest { branch, .. }) if branch == "#5"),
        "{refused:?}"
    );
    assert_eq!(l.gh_calls_of("pr merge")?.len(), 0);
    l.finish().await
}

// A story that says it was not sliced gets no key: Loom cannot tell what it is, and says so.
// AC: TU-05.6
#[tokio::test]
async fn a_slicing_with_a_story_that_cannot_be_keyed_blocks_the_epic() -> Res<()> {
    let l = Loop::new().await?;
    l.slicing().await?;
    let story = "---\ntype: story\ntitle: \"By hand\"\nparent: epic-cart\ncovers: [\"R1\"]\n\
                 origin: manual\n---\n\n# By hand\n";
    let path = format!("{EPIC_FOLDER}/tickets/story-by-hand.md");
    l.rig.script(&json!({"commit_files": {path: story}}))?;
    // The slicer's own check sees it too: the finish is what this is about.
    let run = taken_as_passed(&l).await?;

    finished(&l, run).await?;

    assert_eq!(l.state(&l.epic()).await?, "blocked");
    let Cause::Blocked { note, .. } = l.cause(&l.epic()).await? else {
        return Err("not a block".into());
    };
    assert!(
        note.contains("story-by-hand.md") && note.contains("origin: manual"),
        "{note}"
    );
    assert!(!has_branch(&l.rig.world.planning_remote, "loom/slice-SH-1"));
    l.finish().await
}

// The section must fit GitHub's limit beside the worker's own text: the run records have the rest.
// AC: TU-05.3
#[tokio::test]
async fn the_section_lists_forty_decisions_and_says_how_many_more_there_are() -> Res<()> {
    let l = Loop::new().await?;
    let refiner = refined(&l).await?;
    let runs = &l.deps.stores.runs;
    let asked = runs.calls(refiner).await?;
    let answered = asked
        .iter()
        .find(|c| {
            c.reply
                .as_ref()
                .is_some_and(|r| r.outcome == Outcome::Answered)
        })
        .ok_or("no question was answered")?
        .clone();
    for n in 0..44 {
        let mut call = answered.clone();
        call.seq = 100 + n;
        call.ask.question = format!("Question {n}?");
        runs.call(refiner, &call).await?;
    }
    let run = implemented(&l).await?;

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    let bodies = l.bodies()?;
    let body = bodies.first().ok_or("no body")?;
    assert_eq!(body.matches(ANSWER).count(), 40, "{body}");
    assert!(body.contains("  - and 5 more\n"), "{body}");
    l.finish().await
}

// More commits than Loom looks through: it cannot tell whose they are, so it replaces nothing.
// AC: TU-05.4
#[tokio::test]
async fn a_story_branch_too_long_to_look_through_is_not_overwritten() -> Res<()> {
    let l = Loop::new().await?;
    let (_, failed) = failed_implementer(&l).await?;
    let component = l.rig.world.component.clone();
    let mut stream = format!(
        "reset refs/heads/story/SH-2\nfrom {}\n\n",
        tip(&component, "story/SH-2")
    );
    for _ in 0..=loom::inspect::MAX_RANGE_COMMITS {
        stream.push_str("commit refs/heads/story/SH-2\ncommitter T <t@x> 0 +0000\ndata 1\nc\n\n");
    }
    let mut import = std::process::Command::new("git")
        .current_dir(&component)
        .args(["fast-import", "--quiet"])
        .stdin(std::process::Stdio::piped())
        .spawn()?;
    std::io::Write::write_all(import.stdin.as_mut().ok_or("no stdin")?, stream.as_bytes())?;
    drop(import.stdin.take());
    assert!(import.wait()?.success());
    let long = tip(&component, "story/SH-2");

    step(
        &l,
        Step::Retry {
            item: l.story(),
            role: Role::Implementer,
            failed,
        },
    )
    .await?;

    assert_eq!(tip(&component, "story/SH-2"), long, "not overwritten");
    assert_eq!(l.state(&l.story()).await?, "blocked");
    let Cause::Blocked { run, note } = l.cause(&l.story()).await? else {
        return Err("not a block".into());
    };
    assert_eq!(run, Some(failed));
    assert!(note.contains("cannot tell what replacing"), "{note}");
    assert_eq!(l.runs(&l.story()).await?.len(), 2, "no new run started");
    l.finish().await
}
