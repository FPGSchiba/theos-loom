//! Slicings that meet other changes of the planning repo (spec R-o): other slicings, a story that
//! took a key meanwhile. Over the sandbox (`sandbox.rs`), like the rest of the loop's tests; part of
//! the `steps` test binary.

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use loom::reconciler::PollSource;
use loom_core::decider::{
    ApprovalCall, BoxFuture, Decider, DeciderContext, DeciderError, IntakeVerdict, SlicingPr,
    SlicingVerdict,
};
use loom_core::kit::{AskDecider, DeciderReply, Role};
use loom_core::reconcile::Step;
use loom_core::state::{EpicState, ItemKind, ItemRef, StoryState, Target};
use serde_json::json;

use crate::sandbox::{
    BACKLOG, BACKLOG_FILE, BARE_EPIC, PROJECT, REVIEW, REVIEW_EPIC, Sandbox, WITH_STORY,
    WITHOUT_STORIES, commit_as_jann, fixture, merge_as_jann,
};
use crate::support::stand_in::StandIn;
use crate::world::Res;

/// Everything but the epic without stories of the component `sandbox`.
const ONLY_THE_BARE_EPIC: [&str; 3] = [WITH_STORY, BACKLOG_FILE, REVIEW];
/// A second epic without stories, whose key has the first one's prefix.
const SECOND: &str = "SB-5";

/// Adds the second bare epic to the planning repo, beside the first.
fn add_second_epic(sb: &Sandbox) -> Res<()> {
    let first = fixture(&format!("{WITHOUT_STORIES}/epic-farewell.md"))?;
    let epic = first
        .replace("key: SB-3", &format!("key: {SECOND}"))
        .replace("Farewells", "Waves");
    let initiative = "components/sandbox/initiative-sandbox/tickets";
    let table = fixture(&format!("{initiative}/tickets.toml"))?;
    let table = format!(
        "{table}\n[[epic]]\nid = 3\nslug = \"epic-wave\"\ntitle = \"Waves\"\ncovers = [\"R2\"]\n"
    );
    sb.l.commit_to_planning(&[
        (&format!("{initiative}/epic-wave/epic-wave.md"), &epic),
        (&format!("{initiative}/tickets.toml"), &table),
    ])
}

/// The keys of the stories in the state store that belong to `epic`.
async fn keys_of(sb: &Sandbox, epic: &str) -> Res<BTreeSet<String>> {
    Ok(sb
        .l
        .deps
        .stores
        .state
        .snapshot(PROJECT)
        .await?
        .into_iter()
        .map(|s| s.item)
        .filter(|i| i.kind == ItemKind::Story && i.epic.as_deref() == Some(epic))
        .map(|i| i.key)
        .collect())
}

async fn prs(sb: &Sandbox, epic: &ItemRef) -> Res<Vec<loom_store::runs::PrRow>> {
    let runs = &sb.l.deps.stores.runs;
    Ok(runs.prs_of(PROJECT, epic.kind, &epic.key).await?)
}

// Two slicers from one tree would both take the next free keys, and the poller leaves out every
// story whose key another one carries.
// AC: TU-05.6
#[tokio::test]
async fn two_bare_epics_with_one_prefix_are_sliced_into_stories_with_distinct_keys() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BARE_EPIC).await?;
    add_second_epic(&sb)?;
    let epics = [BARE_EPIC, SECOND].map(|key| Sandbox::epic(key, "sandbox"));

    sb.run_until(Duration::from_millis(500), "both epics active", async |s| {
        for epic in &epics {
            if s.l.state(epic).await? != "active" {
                return Ok(false);
            }
        }
        Ok(true)
    })
    .await?;
    sb.drive(2).await?;

    let (first, second) = (keys_of(&sb, BARE_EPIC).await?, keys_of(&sb, SECOND).await?);
    assert_eq!((first.len(), second.len()), (2, 2), "{first:?} {second:?}");
    assert!(first.is_disjoint(&second), "{first:?} {second:?}");
    // Each epic needed one slicing: the second waited for the first instead of being thrown away.
    for epic in &epics {
        assert_eq!(prs(&sb, epic).await?.len(), 1, "{}", epic.key);
    }
    sb.finish().await
}

// Nobody finishes what an implementer or a slicer did when the decider sent a question of it to a
// human: the run is captured, closed and never judged, its item is blocked, and nobody waits for it.
// AC: TU-05.4, TU-05.6
#[tokio::test]
async fn an_implementer_or_slicer_whose_question_escalated_is_closed_and_blocks_its_item() -> Res<()>
{
    for role in [Role::Implementer, Role::Slicer] {
        let decider = Arc::new(crate::Custom {
            escalate: true,
            ..crate::Custom::default()
        });
        let without = match role {
            Role::Slicer => ONLY_THE_BARE_EPIC,
            Role::Implementer | Role::Refiner => [BACKLOG_FILE, REVIEW, WITHOUT_STORIES],
        };
        let sb = Sandbox::deciding(&without, decider).await?;
        sb.l.rig.script(&json!({"asks": "Is this right?"}))?;
        let item = match role {
            Role::Slicer => {
                add_second_epic(&sb)?;
                Sandbox::epic(BARE_EPIC, "sandbox")
            }
            Role::Implementer | Role::Refiner => {
                let story = Sandbox::story(crate::sandbox::STORY, Some(crate::sandbox::EPIC));
                let active = [EpicState::Intake, EpicState::Active].map(Target::Epic);
                let epic = Sandbox::epic(crate::sandbox::EPIC, "sandbox");
                sb.l.seed(&epic, &active).await?;
                let refined = [
                    StoryState::Queued,
                    StoryState::Refining,
                    StoryState::Refined,
                ];
                sb.l.seed(&story, &refined.map(Target::Story)).await?;
                story
            }
        };
        sb.drive_until("its run ended", async |s| {
            Ok(s.l.runs(&item).await?.iter().any(|r| r.ended_at.is_some()))
        })
        .await?;
        let run = sb.l.last_run(&item).await?;

        let of_it = async |sb: &Sandbox| -> Res<Vec<Step>> {
            let steps = sb.rec.pass(PollSource::Fresh).await?;
            sb.rec.idle().await;
            let of_it = crate::reconciler::of_item(&steps, &item.key);
            Ok(of_it.into_iter().cloned().collect())
        };
        let settle = of_it(&sb).await?;
        let row = sb.l.runs(&item).await?.remove(0);
        let block = of_it(&sb).await?;

        assert!(
            matches!(settle.as_slice(), [Step::Settle { run: of, .. }] if *of == run),
            "{role}: {settle:?}"
        );
        assert!(
            matches!(block.as_slice(), [Step::Block { runs, .. }] if *runs == [run]),
            "{role}: {block:?}"
        );
        assert_eq!(sb.l.state(&item).await?, "blocked", "{role}");
        assert!(row.captured_at.is_some() && row.closed_at.is_some());
        assert!(row.verdict.is_none(), "{row:?}");
        assert_eq!(sb.l.runs(&item).await?.len(), 1, "{role}");
        for what in ["runs", "captures"] {
            let left = sb.l.rig.world.data.join(what).join(run.to_string());
            assert!(!left.exists(), "{}", left.display());
        }
        if role == Role::Slicer {
            let second = Sandbox::epic(SECOND, "sandbox");
            sb.drive_until("the other epic's slicer", async |s| {
                Ok(!s.l.runs(&second).await?.is_empty())
            })
            .await?;
        }
        sb.finish().await?;
    }
    Ok(())
}

// A backlog story is pushed while the slicing PR is open: it takes a key the slicing gave out.
// AC: TU-05.6
#[tokio::test]
async fn a_slicing_whose_key_a_backlog_story_took_is_returned_and_sliced_again() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BARE_EPIC).await?;
    let epic = Sandbox::epic(BARE_EPIC, "sandbox");
    sb.drive_until("the slicing PR", async |s| {
        Ok(!prs(s, &epic).await?.is_empty())
    })
    .await?;
    let first = prs(&sb, &epic).await?[0].number;
    // `SB-4` is the first key after the epic's own.
    sb.l.commit_to_planning(&[(BACKLOG_FILE, &fixture(BACKLOG_FILE)?)])?;

    sb.drive_until("the epic active", async |s| {
        Ok(s.l.state(&epic).await? == "active")
    })
    .await?;

    assert_eq!(sb.gh_pr(first)?["state"], "CLOSED");
    let comments = sb.l.comments()?;
    let comment = comments.first().ok_or("no comment")?;
    assert!(
        comment.contains(BACKLOG) && comment.contains("sliced again"),
        "{comment}"
    );
    let all = prs(&sb, &epic).await?;
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(sb.gh_pr(all[1].number)?["state"], "MERGED");
    sb.drive(2).await?;
    let keys = keys_of(&sb, BARE_EPIC).await?;
    assert_eq!(keys.len(), 2, "{keys:?}");
    assert!(!keys.contains(BACKLOG), "{keys:?}");
    // The backlog story is not left out: it entered the loop.
    assert_ne!(sb.l.state(&Sandbox::story(BACKLOG, None)).await?, "none");
    sb.finish().await
}

// An error the planning repo had before the slicing is nobody's to fix in it: it neither fails the
// slicer nor blocks the epic, and it is still there after the merge.
// AC: TU-05.6
#[tokio::test]
async fn a_slicing_goes_through_a_planning_repo_that_had_an_error_before() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BARE_EPIC).await?;
    let epic = Sandbox::epic(BARE_EPIC, "sandbox");
    let broken = fixture(BACKLOG_FILE)?.replace("key: SB-4", "key: SB-90\nafter: [\"SB-99\"]");
    sb.l.commit_to_planning(&[(BACKLOG_FILE, &broken)])?;

    sb.drive_until("the epic active", async |s| {
        Ok(s.l.state(&epic).await? == "active")
    })
    .await?;

    assert_eq!(prs(&sb, &epic).await?.len(), 1);
    assert_eq!(sb.l.runs(&epic).await?.len(), 1);
    sb.finish().await
}

/// What happens in the planning repo while the decider decides; it happens once.
type Meanwhile = Mutex<Option<Box<dyn FnOnce() -> Result<(), String> + Send>>>;

fn now(meanwhile: &Meanwhile) -> Result<(), DeciderError> {
    let what = meanwhile
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    what.map_or(Ok(()), |f| f()).map_err(DeciderError::Failed)
}

/// The stand-in, with somebody at work while it decides, and with the verdict on a slicing given.
#[derive(Default)]
struct Busy {
    inner: StandIn,
    during_intake: Meanwhile,
    during_review: Meanwhile,
    slicing: Option<SlicingVerdict>,
}

impl Decider for Busy {
    fn available(&self) -> BoxFuture<'_, Result<(), DeciderError>> {
        Box::pin(async { Ok(()) })
    }

    fn answer<'a>(
        &'a self,
        ask: &'a AskDecider,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        self.inner.answer(ask, ctx)
    }

    fn approve<'a>(
        &'a self,
        ask: &'a AskDecider,
        ctx: &'a DeciderContext,
        call: &'a ApprovalCall<'a>,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        self.inner.approve(ask, ctx, call)
    }

    fn review_slicing<'a>(
        &'a self,
        pr: &'a SlicingPr,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<SlicingVerdict, DeciderError>> {
        Box::pin(async move {
            now(&self.during_review)?;
            match &self.slicing {
                Some(verdict) => Ok(verdict.clone()),
                None => self.inner.review_slicing(pr, ctx).await,
            }
        })
    }

    fn intake_epic<'a>(
        &'a self,
        epic: &'a ItemRef,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        Box::pin(async move {
            now(&self.during_intake)?;
            self.inner.intake_epic(epic, ctx).await
        })
    }

    fn intake_story<'a>(
        &'a self,
        story: &'a ItemRef,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        self.inner.intake_story(story, ctx)
    }
}

/// How many times the epic was taken in.
async fn intakes(sb: &Sandbox, epic: &ItemRef) -> Res<usize> {
    let state = &sb.l.deps.stores.state;
    let events = state.events(PROJECT, epic.kind, &epic.key).await?;
    Ok(events.iter().filter(|e| e.to.name() == "intake").count())
}

// The pull request is merged when the decider returns it: its stories are in the planning repo, so
// the epic goes on with them instead of being sliced a second time.
// AC: TU-05.6
#[tokio::test]
async fn a_slicing_jann_merged_while_the_decider_returned_it_is_not_sliced_again() -> Res<()> {
    let decider = Arc::new(Busy {
        slicing: Some(SlicingVerdict::Returned {
            reasons: vec!["too coarse".into()],
        }),
        ..Busy::default()
    });
    let sb = Sandbox::deciding(&ONLY_THE_BARE_EPIC, decider.clone()).await?;
    let gh_state = sb.gh_state();
    // The first pull request of a sandbox has the number 1.
    *decider.during_review.lock().map_err(|e| e.to_string())? = Some(Box::new(move || {
        merge_as_jann(&gh_state, 1, "--squash").map_err(|e| e.to_string())
    }));
    let epic = Sandbox::epic(BARE_EPIC, "sandbox");

    sb.drive_until("the epic active", async |s| {
        Ok(s.l.state(&epic).await? == "active")
    })
    .await?;

    let all = prs(&sb, &epic).await?;
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].state, loom_store::runs::PrState::Merged);
    assert_eq!(sb.l.runs(&epic).await?.len(), 1, "no second slicer run");
    assert_eq!(keys_of(&sb, BARE_EPIC).await?.len(), 2);
    sb.finish().await
}

// The same, found only when the next slicer is about to start: closing the returned pull request
// had failed, and Jann merged it since.
// AC: TU-05.6
#[tokio::test]
async fn a_slicer_does_not_start_over_a_slicing_that_was_merged_since() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BARE_EPIC).await?;
    let epic = Sandbox::epic(BARE_EPIC, "sandbox");
    sb.drive_until("the slicing PR", async |s| {
        Ok(!prs(s, &epic).await?.is_empty())
    })
    .await?;
    let number = prs(&sb, &epic).await?[0].number;
    let returned = SlicingVerdict::Returned {
        reasons: vec!["too coarse".into()],
    };
    let verdicts = &sb.l.deps.stores.verdicts;
    verdicts
        .record_slicing(crate::sandbox::PLANNING_SLUG, number, &returned)
        .await?;
    sb.jann_merges(number)?;

    sb.drive_until("the epic active", async |s| {
        Ok(s.l.state(&epic).await? == "active")
    })
    .await?;

    assert_eq!(sb.l.runs(&epic).await?.len(), 1, "no second slicer run");
    assert_eq!(prs(&sb, &epic).await?.len(), 1);
    sb.finish().await
}

// Whichever way Jann merges a slicing, every commit it leaves on the branch is the slicing's.
// AC: TU-05.6
#[tokio::test]
async fn a_slicing_of_several_commits_is_no_change_by_jann_however_it_is_merged() -> Res<()> {
    for how in ["--squash", "--merge", "--rebase"] {
        let sb = Sandbox::new(&[WITH_STORY, WITHOUT_STORIES, BACKLOG_FILE]).await?;
        let epic = Sandbox::epic(REVIEW_EPIC, "sandbox-review");
        sb.drive_until("the slicing PR", async |s| {
            Ok(!prs(s, &epic).await?.is_empty())
        })
        .await?;
        let number = prs(&sb, &epic).await?[0].number;
        // A second commit on the pull request, which brings the epic a story more.
        let tickets = format!("{REVIEW}/initiative-review/tickets/epic-welcome/tickets");
        let branch = format!("loom/slice-{REVIEW_EPIC}");
        let remote = &sb.l.rig.world.planning_remote;
        let story = Sandbox::show(remote, &branch, &format!("{tickets}/story-first.md"))?;
        let third = story.replace("key: SR-2", "key: SR-9");
        assert_ne!(third, story);
        let path = format!("{tickets}/story-third.md");
        let head = commit_as_jann(remote, &branch, &[(&path, &third)])?;
        sb.move_head(number, &head)?;
        merge_as_jann(&sb.gh_state(), number, how)?;

        sb.drive_until("the epic active", async |s| {
            Ok(s.l.state(&epic).await? == "active")
        })
        .await?;
        sb.drive(3).await?;

        assert_eq!(intakes(&sb, &epic).await?, 1, "{how}");
        assert_eq!(keys_of(&sb, REVIEW_EPIC).await?.len(), 3, "{how}");
        sb.finish().await?;
    }
    Ok(())
}

// Jann edits the epic while its intake is under way: the intake is asked again for the edit, which
// is then no news any more when the slicing is merged.
// AC: TU-05.6
#[tokio::test]
async fn an_edit_that_the_intake_judged_does_not_count_against_the_slicing_merge() -> Res<()> {
    let decider = Arc::new(Busy::default());
    let sb = Sandbox::deciding(&ONLY_THE_BARE_EPIC, decider.clone()).await?;
    let epic = Sandbox::epic(BARE_EPIC, "sandbox");
    let remote = sb.l.rig.world.planning_remote.clone();
    let file = format!("{WITHOUT_STORIES}/epic-farewell.md");
    let edited = format!("{}\nA clearer requirement.\n", fixture(&file)?);
    *decider.during_intake.lock().map_err(|e| e.to_string())? = Some(Box::new(move || {
        commit_as_jann(&remote, "main", &[(&file, &edited)])
            .map(drop)
            .map_err(|e| e.to_string())
    }));

    sb.drive_until("the epic active", async |s| {
        Ok(s.l.state(&epic).await? == "active")
    })
    .await?;
    sb.drive(3).await?;

    assert_eq!(intakes(&sb, &epic).await?, 1);
    assert_eq!(sb.l.state(&epic).await?, "active");
    sb.finish().await
}

// Jann wrote a story himself while the epic was sliced, in the file the slicer took: GitHub could not
// merge the two, so the slicing is returned instead of being tried again and again.
// AC: TU-05.6
#[tokio::test]
async fn a_slicing_that_conflicts_with_the_branch_is_returned() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BARE_EPIC).await?;
    let epic = Sandbox::epic(BARE_EPIC, "sandbox");
    sb.drive_until("the slicing PR", async |s| {
        Ok(!prs(s, &epic).await?.is_empty())
    })
    .await?;
    let first = prs(&sb, &epic).await?[0].number;
    let own = fixture(BACKLOG_FILE)?.replace("key: SB-4", "key: SB-70\nparent: epic-farewell");
    let path = format!("{WITHOUT_STORIES}/tickets/story-first.md");
    sb.l.commit_to_planning(&[(&path, &own)])?;

    sb.drive_until("the slicing returned", async |s| {
        Ok(s.gh_pr(first)?["state"] == "CLOSED")
    })
    .await?;

    let comments = sb.l.comments()?;
    let comment = comments.first().ok_or("no comment")?;
    assert!(comment.contains("it conflicts with"), "{comment}");
    assert_eq!(sb.l.gh_calls_of("pr merge")?.len(), 0);
    let remote = &sb.l.rig.world.planning_remote;
    let kept = Sandbox::show(remote, "main", &path)?;
    assert!(kept.contains("key: SB-70"), "{kept}");
    sb.finish().await
}

// A verdict from before Loom kept the commit it judged: what changed since cannot be told, so the
// epic is taken in once more rather than have a change of Jann's lost behind the merge.
// AC: TU-05.6
#[tokio::test]
async fn an_intake_that_names_no_commit_costs_another_intake_and_loses_nothing() -> Res<()> {
    let sb = Sandbox::new(&[WITH_STORY, WITHOUT_STORIES, BACKLOG_FILE]).await?;
    let epic = Sandbox::epic(REVIEW_EPIC, "sandbox-review");
    sb.drive_until("the slicing PR", async |s| {
        Ok(!prs(s, &epic).await?.is_empty())
    })
    .await?;
    sqlx::query("update intake_verdicts set commit_sha = null")
        .execute(sb.l.rig.db.pool())
        .await?;
    sb.jann_merges(prs(&sb, &epic).await?[0].number)?;

    sb.drive_until("a second intake", async |s| {
        Ok(intakes(s, &epic).await? == 2)
    })
    .await?;
    sb.drive_until("the epic active again", async |s| {
        Ok(s.l.state(&epic).await? == "active")
    })
    .await?;
    assert_eq!(sb.l.runs(&epic).await?.len(), 0, "it is not sliced again");
    assert_eq!(keys_of(&sb, REVIEW_EPIC).await?.len(), 2);
    sb.finish().await
}
