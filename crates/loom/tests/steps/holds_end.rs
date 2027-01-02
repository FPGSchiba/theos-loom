//! Who ends a hold, and who counts its tries (spec P05 §11.3): every hold has somebody who
//! can end it, whatever one item does, and a slow try loses neither its failure nor its success. Part of
//! the `steps` test binary (included from `steps.rs`).

use std::fs;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use loom::reconciler::{PollSource, no_sweep};
use loom::step::StepDeps;
use loom_core::fault::{Fault, Place};
use loom_core::reconcile::holds::{StepKind, gap};
use loom_core::run::StopCause;
use loom_core::state::{ItemRef, StoryState, Target};
use loom_store::holds::NextTry;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::Custom;
use crate::edges::refuse_pushes;
use crate::faults::{moved, own, repository};
use crate::holds::{
    ONLY_THE_BACKLOG_STORY, ONLY_THE_BARE_EPIC, ONLY_THE_STORY, PATIENCE, add_stories, all_runs,
    now, only_hold, story, until_held,
};
use crate::loop_world::Loop;
use crate::reconciler::{Gate, epic_left_alone, eventually, reconciler};
use crate::sandbox::{self, BACKLOG, BACKLOG_FILE, BARE_EPIC, Sandbox, WITHOUT_STORIES};
use crate::world::Res;

/// A story of no epic that waits for its refiner, in the planning repo and in the store.
async fn queue(sb: &Sandbox, key: &str) -> Res<ItemRef> {
    add_stories(sb, "sandbox", &[key])?;
    let item = Sandbox::story(key, None);
    sb.l.seed(&item, &[Target::Story(StoryState::Queued)])
        .await?;
    Ok(item)
}

/// Holds `places` for `kind` as an earlier try left them, due now.
pub async fn hold_due(l: &Loop, places: &[Place], kind: StepKind) -> Res<()> {
    for place in places {
        let fault = Fault::new(place.clone(), "it was broken");
        l.hold_store().fail(&fault, kind, NextTry::At(1), 1).await?;
    }
    Ok(())
}

/// What is held now, oldest first: its place and kind, and how many tries failed.
async fn held(l: &Loop) -> Res<Vec<(Place, StepKind, u32)>> {
    let holds = l.holds().await?.into_iter();
    Ok(holds.map(|h| (h.place, h.kind, h.tries)).collect())
}

/// Whether a run of `item` starts within three passes, each after every gap.
async fn starts(sb: &Sandbox, item: &ItemRef) -> Res<bool> {
    for _ in 0..3 {
        sb.drive(1).await?;
        sb.l.gaps_pass().await?;
    }
    Ok(!sb.l.runs(item).await?.is_empty())
}

// GitHub refuses one story's push for good and was away for one of its tries: the repository works, and
// nobody but that story would ever end its hold.
// AC: TU-05.4, TU-05.1
#[tokio::test]
async fn a_push_that_is_refused_for_good_holds_back_its_story_only() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?.with_gaps(1);
    refuse_pushes(&sb.component)?;
    let refused = until_held(&sb).await?.place;
    let gone = moved(&sb.component)?;
    sb.l.gaps_pass().await?;
    sb.drive(1).await?;
    let away = repository(sandbox::COMPONENT_SLUG);
    let finish = StepKind::Finish;
    assert_eq!(held(&sb.l).await?, [(away, finish, 1)]);
    fs::rename(gone, &sb.component)?;
    // The disk failed it once as well.
    hold_due(&sb.l, &[Place::Host], finish).await?;
    let other = queue(&sb, "SB-7").await?;

    sb.l.gaps_pass().await?;
    sb.drive(1).await?;

    // Refused again: that is its own matter, and the places it used answered.
    assert_eq!(held(&sb.l).await?, [(refused, finish, 1)]);
    assert!(starts(&sb, &other).await?);
    sb.finish().await
}

// The decider was away for one intake, and then it always fails on that epic while it says that it is
// there.
// AC: TU-05.4
#[tokio::test]
async fn an_intake_that_always_fails_does_not_keep_the_decider_held() -> Res<()> {
    let decider = Custom {
        misses_an_intake: AtomicBool::new(true),
        chokes_on: Some(BARE_EPIC.to_owned()),
        ..Custom::default()
    };
    let sb = Sandbox::deciding(&ONLY_THE_BARE_EPIC, Arc::new(decider))
        .await?
        .with_gaps(1);
    let away = until_held(&sb).await?;
    assert_eq!((away.place, away.kind), (Place::Decider, StepKind::Intake));
    let other = queue(&sb, "SB-7").await?;

    sb.l.gaps_pass().await?;
    sb.drive(1).await?;

    let epic = own(&Sandbox::epic(BARE_EPIC, "sandbox"));
    assert_eq!(held(&sb.l).await?, [(epic, StepKind::Intake, 1)]);
    assert!(starts(&sb, &other).await?);
    sb.finish().await
}

// AC: TU-05.6, TU-05.4
#[tokio::test]
async fn a_merge_that_is_refused_for_good_holds_back_its_epic_only() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BARE_EPIC).await?.with_gaps(1);
    sb.l.refuse_merges(100)?;
    let refused = until_held(&sb).await?.place;
    sb.l.github_is_away(true)?;
    sb.l.gaps_pass().await?;
    sb.drive(1).await?;
    let away = repository(sandbox::PLANNING_SLUG);
    let slicing = StepKind::SlicingPr;
    assert_eq!(held(&sb.l).await?, [(away, slicing, 1)]);
    sb.l.github_is_away(false)?;
    hold_due(&sb.l, &[Place::Host], slicing).await?;
    let other = queue(&sb, "SB-7").await?;

    sb.l.gaps_pass().await?;
    sb.drive(1).await?;

    assert_eq!(held(&sb.l).await?, [(refused, slicing, 1)]);
    assert!(starts(&sb, &other).await?);
    sb.finish().await
}

// A start that cannot even find its repository says nothing of the account: only the model's own word
// does, and no paid run may be used up to find out.
// AC: TU-05.4
#[tokio::test]
async fn a_start_that_fails_for_itself_ends_the_host_s_hold_and_never_the_account_s() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?.with_gaps(1);
    sb.jann_edits("components/sandbox/component.toml", |text| {
        let url = format!("repo = \"{}\"", sb.component.display());
        text.replace(&url, "repo = \"nowhere\"")
    })?;
    let component = until_held(&sb).await?.place;
    hold_due(&sb.l, &[Place::Host, Place::Claude], StepKind::Start).await?;

    sb.l.gaps_pass().await?;
    sb.drive(1).await?;

    let start = StepKind::Start;
    assert_eq!(
        held(&sb.l).await?,
        [(Place::Claude, start, 1), (component, start, 2)]
    );
    assert_eq!(all_runs(&sb.l).await?, []);
    sb.finish().await
}

// The disk failed one finish, and then that story's repository is gone for good: only what uses it waits.
// AC: TU-05.4, TU-05.1
#[tokio::test]
async fn a_repository_that_is_gone_for_good_does_not_keep_the_host_held() -> Res<()> {
    let without = [
        WITHOUT_STORIES,
        BACKLOG_FILE,
        "components/sandbox-review/initiative-review",
    ];
    let sb = Sandbox::new(&without).await?.with_gaps(1);
    sb.drive_until("the refiner judged", async |s| {
        let runs = s.l.runs(&story()).await?;
        Ok(runs.iter().any(|r| r.verdict.is_some()))
    })
    .await?;
    hold_due(&sb.l, &[Place::Host], StepKind::Finish).await?;
    moved(&sb.component)?;
    add_stories(&sb, "sandbox-review", &["SR-5"])?;
    let other = ItemRef {
        component: "sandbox-review".into(),
        ..Sandbox::story("SR-5", None)
    };
    sb.l.seed(&other, &[Target::Story(StoryState::Queued)])
        .await?;

    sb.drive(1).await?;

    let gone = repository(sandbox::COMPONENT_SLUG);
    assert_eq!(held(&sb.l).await?, [(gone, StepKind::Finish, 1)]);
    assert!(starts(&sb, &other).await?);
    sb.finish().await
}

// The decider was away for an intake, and then the planning repo is: who needs only the decider goes on.
// AC: TU-05.4
#[tokio::test]
async fn an_intake_that_the_planning_repo_fails_does_not_keep_the_decider_held() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?.with_gaps(1);
    sb.l.deps.poller.poll().await?;
    hold_due(&sb.l, &[Place::Decider], StepKind::Intake).await?;
    let gone = moved(&sb.l.rig.world.planning_remote)?;

    sb.rec.pass(PollSource::Last).await?;
    sb.rec.idle().await;

    let planning = repository(sandbox::PLANNING_SLUG);
    assert_eq!(held(&sb.l).await?, [(planning, StepKind::Intake, 1)]);
    fs::rename(gone, &sb.l.rig.world.planning_remote)?;
    sb.finish().await
}

// The clone fails before anything is paid, so it says nothing of the account.
// AC: TU-05.4
#[tokio::test]
async fn a_start_that_its_repository_fails_keeps_only_the_account_s_hold() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let start = StepKind::Start;
    hold_due(&l, &[Place::Host, Place::Claude], start).await?;
    let gone = moved(&l.rig.world.component)?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());

    rec.pass(PollSource::Last).await?;
    rec.idle().await;

    let away = repository(crate::loop_world::COMPONENT_SLUG);
    assert_eq!(
        held(&l).await?,
        [(Place::Claude, start, 1), (away, start, 1)]
    );
    assert_eq!(all_runs(&l).await?, []);
    fs::rename(gone, &l.rig.world.component)?;
    l.finish().await
}

// The poll is the only step of its kind. Git went to the planning repo, so the host is not what stops it
// any more, and the component's work goes on.
// AC: TU-05.4, TU-05.1
#[tokio::test]
async fn a_poll_that_the_planning_repo_fails_got_past_the_host() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?.with_gaps(1);
    let other = queue(&sb, "SB-7").await?;
    sb.l.deps.poller.poll().await?;
    hold_due(&sb.l, &[Place::Host], StepKind::Poll).await?;
    let gone = moved(&sb.l.rig.world.planning_remote)?;

    sb.drive(1).await?;

    let holds = held(&sb.l).await?;
    let planning = repository(sandbox::PLANNING_SLUG);
    assert!(holds.contains(&(planning, StepKind::Poll, 1)), "{holds:?}");
    assert!(!holds.iter().any(|h| h.0 == Place::Host), "{holds:?}");
    assert_eq!(sb.l.runs(&other).await?.len(), 1);
    fs::rename(gone, &sb.l.rig.world.planning_remote)?;
    sb.finish().await
}

/// The sandbox with the backlog story and a second one, both judged and not finished, and the gate that
/// can hold their finishes up.
async fn two_finishes() -> Res<(Sandbox, Arc<Gate>)> {
    let mut sb = Sandbox::new(&ONLY_THE_BACKLOG_STORY).await?;
    let gate = Gate::over(Arc::clone(&sb.l.deps.driver));
    gate.release.add_permits(10);
    sb.l.deps.driver = gate.clone();
    let sb = sb.with_gaps(2);
    add_stories(&sb, "sandbox", &["SB-7"])?;
    sb.drive_until("both refiners judged", async |s| {
        let mut judged = 0;
        for key in [BACKLOG, "SB-7"] {
            let runs = s.l.runs(&Sandbox::story(key, None)).await?;
            judged += runs.iter().filter(|r| r.verdict.is_some()).count();
            assert!(runs.iter().all(|r| r.closed_at.is_none()), "not together");
        }
        Ok(judged == 2)
    })
    .await?;
    Ok((sb, gate))
}

// Each try takes longer than its gap, so another story's begins meanwhile: every failure counts all the
// same, and the gaps grow.
// AC: TU-05.4
#[tokio::test]
async fn tries_that_take_longer_than_their_gap_all_count() -> Res<()> {
    let (sb, gate) = two_finishes().await?;
    let gone = moved(&sb.component)?;
    sb.drive(1).await?;
    let first = only_hold(&sb.l).await?;
    assert_eq!((first.kind, first.tries), (StepKind::Finish, 1));
    gate.finishes_wait.store(true, Ordering::SeqCst);

    for begun in 1..=2 {
        sb.l.gaps_pass().await?;
        sb.rec.pass(PollSource::Last).await?;
        let there = || async { Ok(gate.finishing.load(Ordering::SeqCst) == begun) };
        eventually("a finish to begin", there).await?;
        // Times are whole seconds: the next try is moved to another one.
        tokio::time::sleep(Duration::from_millis(1100)).await;
    }
    gate.finish.add_permits(2);
    sb.rec.idle().await;

    let hold = only_hold(&sb.l).await?;
    assert_eq!(hold.place, repository(sandbox::COMPONENT_SLUG));
    assert_eq!(hold.tries, 3);
    let wait = hold.next_try.ok_or("no next try")? - now(&sb.l).await?;
    let longest = i64::try_from(gap(3, 60))?;
    assert!(wait > i64::try_from(gap(2, 60))?, "{wait}");
    assert!(wait <= longest, "{wait}");
    fs::rename(gone, &sb.component)?;
    sb.finish().await
}

// The account works again. Its try is slow, so a second one has begun by the time the first one's model
// speaks: nothing failed since, so that is the end of the hold.
// AC: TU-05.4
#[tokio::test]
async fn a_try_that_got_past_the_place_ends_the_hold_also_when_another_one_has_begun() -> Res<()> {
    let mut sb = Sandbox::new(&ONLY_THE_BACKLOG_STORY).await?;
    let gate = Gate::over(Arc::clone(&sb.l.deps.driver));
    sb.l.deps.driver = gate.clone();
    let sb = sb.with_gaps(2);
    let first = Sandbox::story(BACKLOG, None);
    sb.l.seed(&first, &[Target::Story(StoryState::Queued)])
        .await?;
    let second = queue(&sb, "SB-7").await?;
    hold_due(&sb.l, &[Place::Claude], StepKind::Start).await?;
    for _ in 0..2 {
        sb.rec.pass(PollSource::Fresh).await?;
        tokio::time::timeout(PATIENCE, gate.entered.notified()).await?;
        sb.l.gaps_pass().await?;
    }

    gate.release.add_permits(1);
    eventually("the first run to end", || async {
        let runs = sb.l.runs(&first).await?;
        Ok(runs.iter().any(|r| r.ended_at.is_some()))
    })
    .await?;

    assert!(
        sb.l.runs(&second).await?.is_empty(),
        "it is still on its way"
    );
    assert_eq!(held(&sb.l).await?, []);
    gate.release.add_permits(1);
    sb.rec.idle().await;
    sb.finish().await
}

// Somebody fails at the place while the try is on its way. Its wait is over sooner, so the next try stays
// where it was; that the place is broken is news all the same.
// AC: TU-05.4
#[tokio::test]
async fn a_failure_since_the_try_began_keeps_the_hold_however_short_its_own_wait_is() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    hold_due(&l, &[Place::Host], StepKind::Start).await?;
    let gate = Gate::over(Arc::clone(&l.deps.driver));
    let deps = StepDeps {
        driver: gate.clone(),
        ..l.deps.clone()
    };
    let rec = reconciler(&l, deps, no_sweep());
    rec.pass(PollSource::Last).await?;
    tokio::time::timeout(PATIENCE, gate.entered.notified()).await?;
    let before = only_hold(&l).await?;
    let fault = Fault::new(Place::Host, "another run lost its container");
    l.hold_store()
        .hold(&fault, StepKind::Start, NextTry::Gap, 1)
        .await?;

    gate.release.add_permits(1);
    rec.idle().await;

    assert!(l.runs(&l.story()).await?[0].ended_at.is_some());
    let hold = only_hold(&l).await?;
    assert_eq!((hold.place, hold.tries), (Place::Host, 1));
    assert_eq!(hold.next_try, before.next_try);
    l.finish().await
}

// The host's hold ends as soon as the worker has started. The next story waits neither for that run's end
// nor for the timer.
// AC: TU-05.4, TU-05.1
#[tokio::test]
async fn a_hold_that_ends_while_a_run_goes_on_wakes_the_loop() -> Res<()> {
    let l = Loop::new().await?;
    epic_left_alone(&l).await?;
    let second = ItemRef {
        key: "SH-3".into(),
        ..l.story()
    };
    for story in [&l.story(), &second] {
        l.seed(story, &[Target::Story(StoryState::Queued)]).await?;
    }
    l.rig.script(&json!({"hang": true}))?;
    hold_due(&l, &[Place::Host], StepKind::Start).await?;
    let rec = reconciler(&l, l.deps.clone(), no_sweep());
    let cancel = CancellationToken::new();
    let running = tokio::spawn({
        let (rec, cancel) = (Arc::clone(&rec), cancel.clone());
        async move { rec.run(cancel).await }
    });

    let both = || async { Ok(l.runs(&l.story()).await?.len() + l.runs(&second).await?.len() == 2) };
    let started = eventually("the second story's run", both).await;

    cancel.cancel();
    l.deps.driver.stop();
    running.await??;
    started?;
    l.finish().await
}

// The run's task died, and nobody knows how far its worker came. The end counts as if the model had spoken
// (ruling D-h), but that is a guess: it does not free the account.
// AC: TU-05.4
#[tokio::test]
async fn a_run_whose_task_died_says_nothing_of_the_account() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    hold_due(&l, &[Place::Claude], StepKind::Start).await?;
    let gate = Gate::over(Arc::clone(&l.deps.driver));
    *gate.dies_with.lock().map_err(|e| e.to_string())? = Some(StopCause::Loom {
        fault: Fault::new(Place::Host, "the run's task failed"),
        worked: true,
    });
    gate.release.add_permits(1);
    let deps = StepDeps {
        driver: gate.clone(),
        ..l.deps.clone()
    };
    let rec = reconciler(&l, deps, no_sweep());

    rec.pass(PollSource::Last).await?;
    rec.idle().await;

    let start = StepKind::Start;
    assert_eq!(
        held(&l).await?,
        [(Place::Claude, start, 1), (Place::Host, start, 1)]
    );
    l.finish().await
}
