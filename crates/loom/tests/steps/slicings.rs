//! Slicings that meet other changes of the planning repo (spec R-o): other slicings, a story that
//! took a key meanwhile. Over the sandbox (`sandbox.rs`), like the rest of the loop's tests; part of
//! the `steps` test binary.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use loom_core::decider::{
    ApprovalCall, BoxFuture, Decider, DeciderContext, DeciderError, IntakeVerdict, SlicingPr,
    SlicingVerdict,
};
use loom_core::kit::{AskDecider, DeciderReply};
use loom_core::state::{ItemKind, ItemRef};

use crate::sandbox::{
    BACKLOG, BACKLOG_FILE, BARE_EPIC, PROJECT, REVIEW, Sandbox, WITH_STORY, WITHOUT_STORIES,
    fixture, merge_as_jann,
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
    let closes = sb.l.gh_calls_of("pr close")?;
    let comment = closes
        .first()
        .and_then(|call| call.last())
        .ok_or("no comment")?;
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

/// Returns every slicing, and merges its pull request first: Jann is faster than the decider.
struct MergedMeanwhile {
    inner: StandIn,
    gh_state: std::sync::OnceLock<std::path::PathBuf>,
}

impl Decider for MergedMeanwhile {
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
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<SlicingVerdict, DeciderError>> {
        Box::pin(async move {
            let state = self
                .gh_state
                .get()
                .ok_or_else(|| DeciderError::Unavailable("not ready".into()))?;
            merge_as_jann(state, pr.number, "--squash")
                .map_err(|e| DeciderError::Failed(e.to_string()))?;
            Ok(SlicingVerdict::Returned {
                reasons: vec!["too coarse".into()],
            })
        })
    }

    fn intake_epic<'a>(
        &'a self,
        epic: &'a ItemRef,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        self.inner.intake_epic(epic, ctx)
    }

    fn intake_story<'a>(
        &'a self,
        story: &'a ItemRef,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        self.inner.intake_story(story, ctx)
    }
}

// The pull request is merged when the decider returns it: its stories are in the planning repo, so
// the epic goes on with them instead of being sliced a second time.
// AC: TU-05.6
#[tokio::test]
async fn a_slicing_jann_merged_while_the_decider_returned_it_is_not_sliced_again() -> Res<()> {
    let decider = Arc::new(MergedMeanwhile {
        inner: StandIn::default(),
        gh_state: std::sync::OnceLock::new(),
    });
    let sb = Sandbox::deciding(&ONLY_THE_BARE_EPIC, decider.clone()).await?;
    decider
        .gh_state
        .set(sb.gh_state())
        .map_err(|_| "set twice")?;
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
