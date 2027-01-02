//! The story loop end to end, without a model (spec §6): the reconciler over the sandbox
//! fixtures (`tests/fixtures/sandbox/`), with the driver on the local launcher, the scripted fake
//! `claude` and the fake `gh` in its remote mode, local bare remotes, a throwaway PostgreSQL and the
//! test stand-in as the decider. One test per acceptance criterion's proof; every test drives the
//! reconciler pass by pass (`Sandbox::drive_until`), so nothing here waits for a timer.
//!
//! Part of the `steps` test binary (included from `steps.rs`): it shares the steps' world.

use std::collections::BTreeSet;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use loom::run_lookup::StoreRunLookup;
use loom_core::kit::Role;
use loom_core::run::{RawStreamStore, RunId, StopCause, StreamKind};
use loom_core::state::{Actor, Cause, ItemKind, ItemRef};
use loom_gate::contract::{LocalPr, StoryCriterion, head_tag_ids, judge_local};
use loom_gate::ports::RunLookup;
use loom_gate::repo::{Checkout, RepoId};
use loom_gate::report::{RuleId, Verdict};
use loom_store::PgRawStreamStore;
use loom_store::runs::{PrRow, RunRow};
use serde_json::{Value, json};

use crate::sandbox::{
    BACKLOG, BACKLOG_FILE, BARE_EPIC, COMPONENT_SLUG, EPIC, PROJECT, REVIEW, REVIEW_EPIC, STORY,
    Sandbox, WITH_STORY, WITHOUT_STORIES,
};
use crate::support::stand_in::ANSWER;
use crate::world::{Res, git};

/// Everything but the epic with a story: the world of the story's tests.
const ONLY_THE_STORY: [&str; 3] = [WITHOUT_STORIES, BACKLOG_FILE, REVIEW];
/// Everything but the epic without stories of the component `sandbox`.
const ONLY_THE_BARE_EPIC: [&str; 3] = [WITH_STORY, BACKLOG_FILE, REVIEW];
/// Everything but the backlog story.
const ONLY_THE_BACKLOG_STORY: [&str; 2] = ["components/sandbox/initiative-sandbox", REVIEW];
/// Everything but the review component's epic.
const ONLY_THE_REVIEW_EPIC: [&str; 3] = [WITH_STORY, WITHOUT_STORIES, BACKLOG_FILE];

fn story() -> ItemRef {
    Sandbox::story(STORY, Some(EPIC))
}

/// Drives the loop until `item` is in `state`.
async fn until_state(sb: &Sandbox, item: &ItemRef, state: &str) -> Res<()> {
    sb.drive_until(&format!("{} {state}", item.key), async |s| {
        Ok(s.l.state(item).await? == state)
    })
    .await
}

/// The sandbox with only the story's epic, the loop run until the story is in review.
async fn in_review() -> Res<Sandbox> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?;
    until_state(&sb, &story(), "in-review").await?;
    Ok(sb)
}

/// The names of the states `item` was in, in order.
async fn history(sb: &Sandbox, item: &ItemRef) -> Res<Vec<String>> {
    let events =
        sb.l.deps
            .stores
            .state
            .events(&item.project, item.kind, &item.key)
            .await?;
    Ok(events.iter().map(|e| e.to.name().to_owned()).collect())
}

async fn runs_of(sb: &Sandbox, item: &ItemRef) -> Res<Vec<RunRow>> {
    sb.l.runs(item).await
}

async fn prs_of(sb: &Sandbox, item: &ItemRef) -> Res<Vec<PrRow>> {
    Ok(sb
        .l
        .deps
        .stores
        .runs
        .prs_of(PROJECT, item.kind, &item.key)
        .await?)
}

/// Whether the run's own check passed.
fn passed(run: &RunRow) -> bool {
    run.stop_cause == Some(StopCause::Completed)
        && run
            .verdict
            .as_ref()
            .is_some_and(|v| v["failures"] == json!([]))
}

// AC: TU-05.1
#[tokio::test]
async fn a_ready_story_becomes_a_pull_request_without_any_input() -> Res<()> {
    let sb = in_review().await?;

    // Two runs, the refiner's and the implementer's, both passed their checks.
    let runs = runs_of(&sb, &story()).await?;
    let roles: Vec<_> = runs.iter().map(|r| (r.role, r.attempt)).collect();
    assert_eq!(roles, [(Role::Refiner, 1), (Role::Implementer, 1)]);
    assert!(runs.iter().all(passed), "{runs:?}");
    // The story went through every state, every move made by Loom: nobody gave any input.
    assert_eq!(
        history(&sb, &story()).await?,
        ["queued", "refining", "refined", "implementing", "in-review"]
    );
    let events =
        sb.l.deps
            .stores
            .state
            .events(PROJECT, ItemKind::Story, STORY)
            .await?;
    assert!(events.iter().all(|e| e.actor == Actor::Loom));
    // One pull request, recorded and present at `gh`, open, from the story's branch.
    let prs = prs_of(&sb, &story()).await?;
    assert_eq!(prs.len(), 1, "{prs:?}");
    assert_eq!(prs[0].repo, COMPONENT_SLUG);
    assert_eq!(prs[0].run, runs[1].id);
    let pr = sb.gh_pr(prs[0].number)?;
    assert_eq!(pr["state"], "OPEN");
    assert_eq!(pr["headRefName"], format!("story/{STORY}"));
    assert_eq!(pr["baseRefName"], "main");
    assert_eq!(
        sb.l.gh_calls_of("pr create")?.len(),
        1,
        "only the implementer opened a pull request"
    );
    // The epic stays active: the story's PR is not merged.
    assert_eq!(sb.l.state(&Sandbox::epic(EPIC, "sandbox")).await?, "active");
    sb.finish().await
}

// AC: TU-05.1
#[tokio::test]
async fn a_ready_backlog_story_runs_through_intake_to_a_pull_request() -> Res<()> {
    // D4: no epic; the story is taken in, accepted, and runs like any other.
    let sb = Sandbox::new(&ONLY_THE_BACKLOG_STORY).await?;
    let backlog = Sandbox::story(BACKLOG, None);

    until_state(&sb, &backlog, "in-review").await?;

    assert_eq!(
        history(&sb, &backlog).await?,
        ["queued", "refining", "refined", "implementing", "in-review"]
    );
    let events =
        sb.l.deps
            .stores
            .state
            .events(PROJECT, ItemKind::Story, BACKLOG)
            .await?;
    assert!(events.iter().all(|e| e.actor == Actor::Loom));
    let runs = runs_of(&sb, &backlog).await?;
    let roles: Vec<_> = runs.iter().map(|r| r.role).collect();
    assert_eq!(roles, [Role::Refiner, Role::Implementer]);
    assert!(runs.iter().all(passed), "{runs:?}");
    let prs = prs_of(&sb, &backlog).await?;
    assert_eq!(prs.len(), 1);
    assert_eq!(
        sb.gh_pr(prs[0].number)?["headRefName"],
        format!("story/{BACKLOG}")
    );
    sb.finish().await
}

// AC: TU-05.2
#[tokio::test]
async fn the_pull_request_meets_r8_and_its_tests_carry_both_criteria_tags() -> Res<()> {
    let sb = in_review().await?;
    let prs = prs_of(&sb, &story()).await?;
    let (number, slug) = (prs[0].number, prs[0].repo.clone());

    // The PR as P06's rules see it: the run record of the PR (`StoreRunLookup`), the PR's title
    // and body from `gh`, its commits and tags from a clone of the branch.
    let repo: RepoId = slug.parse()?;
    let lookup = StoreRunLookup::new(sb.l.deps.stores.runs.clone());
    let record = lookup
        .run_for_pr(&repo, number)
        .await?
        .ok_or("the store has no run record for the pull request")?;
    let runs = runs_of(&sb, &story()).await?;
    assert_eq!(record.story, STORY);
    assert_eq!(
        record.runs,
        runs.iter().map(|r| r.id).collect::<Vec<RunId>>()
    );

    let clone = sb.l.rig.world.file("pr-clone");
    git(
        sb.l.rig.world.tmp.path(),
        &[
            "clone",
            "-q",
            "--branch",
            &format!("story/{STORY}"),
            &sb.component.display().to_string(),
            "pr-clone",
        ],
    )?;
    let checkout = Checkout::at(&clone);
    let head = checkout.resolve("HEAD").await?;
    let base = checkout.merge_base("HEAD", "origin/main").await?;
    let commits = checkout.commits(&base, &head).await?;
    assert_ne!(commits.len(), 0);
    let tagged = head_tag_ids(&checkout, &head).await?;
    let criteria = runs[0]
        .inputs
        .brief
        .story
        .as_ref()
        .ok_or("the brief has no story")?
        .criteria
        .clone();
    assert_eq!(criteria.len(), 2, "the story has two criteria");
    let pr = sb.gh_pr(number)?;
    let results = judge_local(LocalPr {
        number,
        title: pr["title"].as_str().ok_or("no title")?.to_owned(),
        body: pr["body"].as_str().ok_or("no body")?.to_owned(),
        head_sha: head,
        commits,
        run: record,
        criteria: criteria
            .iter()
            .map(|c| StoryCriterion {
                id: c.id.clone(),
                text: c.text.lines().next().unwrap_or_default().to_owned(),
            })
            .collect(),
        tagged: tagged.clone(),
    });

    let verdict = |rule: RuleId| {
        results
            .iter()
            .find(|r| r.rule == rule)
            .map(|r| (r.verdict, r.reasons.clone()))
    };
    // R8: title, commits and body are Conventional Commits and carry the story's trailers.
    assert_eq!(verdict(RuleId::R8), Some((Verdict::Pass, vec![])));
    // R4: both criteria are tagged in the PR's tests.
    assert_eq!(verdict(RuleId::R4), Some((Verdict::Pass, vec![])));
    let ids: BTreeSet<String> = criteria.iter().map(|c| c.id.clone()).collect();
    assert_eq!(tagged, ids);
    sb.finish().await
}

// AC: TU-05.3
#[tokio::test]
async fn a_question_gets_the_stand_ins_answer_and_the_design_lists_the_assumption() -> Res<()> {
    let sb = in_review().await?;
    let runs = runs_of(&sb, &story()).await?;
    let refiner = &runs[0];

    // The question reached `ask_decider` and was answered by the stand-in.
    let calls = sb.l.deps.stores.runs.calls(refiner.id).await?;
    let question = calls
        .iter()
        .find(|c| c.ask.question.starts_with("Which of the two ways"))
        .ok_or("the question is not in decider_calls")?;
    let reply = question.reply.as_ref().ok_or("it got no reply")?;
    assert_eq!(reply.answer, ANSWER);
    assert_eq!(reply.decided_by, loom_core::kit::DecidedBy::StandIn);
    // The two approvals are in the same table.
    assert!(calls.len() >= 3, "{calls:?}");

    // The design the refiner pushed lists the question and the assumption it led to.
    let design_path = refiner
        .inputs
        .brief
        .design_path
        .clone()
        .ok_or("no design path")?;
    let design = Sandbox::show(&sb.component, &format!("story/{STORY}"), &design_path)?;
    let (_, decisions) = design
        .split_once("## Decisions during refinement")
        .ok_or("the design has no Decisions section")?;
    assert!(decisions.contains(&question.ask.question), "{design}");
    assert!(decisions.contains(ANSWER), "{design}");
    // One entry per answered question.
    let answered = calls
        .iter()
        .filter(|c| c.ask.kind == loom_core::kit::AskKind::Question && c.reply.is_some())
        .count();
    let entries = decisions
        .lines()
        .filter(|l| l.trim_start().starts_with("- "))
        .count();
    assert!(entries >= answered, "{entries} entries, {answered} answers");
    sb.finish().await
}

/// What a failing run of `role` leaves: the work dir of the first run is gone, the second's is
/// another one.
fn clones_differ(sb: &Sandbox, first: &RunRow, second: &RunRow) {
    assert_ne!(sb.l.run_dir(first.id), sb.l.run_dir(second.id));
    assert!(
        !sb.l.run_dir(first.id).exists(),
        "the failed run's clone is gone"
    );
}

// AC: TU-05.4
#[tokio::test]
async fn a_refiner_that_fails_once_is_retried_in_a_new_clone_and_passes() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?;
    sb.l.rig.script(&Sandbox::fail_first("refiner", 1))?;

    until_state(&sb, &story(), "in-review").await?;

    let runs = runs_of(&sb, &story()).await?;
    let shape: Vec<_> = runs.iter().map(|r| (r.role, r.attempt)).collect();
    assert_eq!(
        shape,
        [
            (Role::Refiner, 1),
            (Role::Refiner, 2),
            (Role::Implementer, 1)
        ]
    );
    assert!(!passed(&runs[0]));
    assert!(passed(&runs[1]) && passed(&runs[2]), "{runs:?}");
    assert_ne!(runs[0].id, runs[1].id);
    clones_differ(&sb, &runs[0], &runs[1]);
    sb.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_refiner_that_fails_twice_blocks_the_story_naming_both_runs() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?;
    sb.l.rig.script(&Sandbox::fail_first("refiner", 2))?;

    until_state(&sb, &story(), "blocked").await?;
    // The blocked story is left alone: more passes start nothing.
    sb.drive(3).await?;

    let runs = runs_of(&sb, &story()).await?;
    assert_eq!(runs.len(), 2, "one retry, no more: {runs:?}");
    assert!(runs.iter().all(|r| r.role == Role::Refiner && !passed(r)));
    let Cause::Blocked { run, note } = sb.l.cause(&story()).await? else {
        return Err("the story was not blocked".into());
    };
    assert_eq!(run, Some(runs[1].id));
    for r in &runs {
        assert!(note.contains(&r.id.to_string()), "{note}");
    }
    assert!(note.contains("refiner"), "{note}");
    sb.finish().await
}

// A refiner whose clone cannot be captured is failed by it (R-y) and uses its retry.
// AC: TU-05.4
#[tokio::test]
async fn a_refiner_whose_capture_fails_once_is_retried_and_passes() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?;
    sb.l.rig
        .script(&json!({"break_clone_first": {"refiner": 1}}))?;

    until_state(&sb, &story(), "in-review").await?;

    let runs = runs_of(&sb, &story()).await?;
    let shape: Vec<_> = runs.iter().map(|r| (r.role, r.attempt)).collect();
    assert_eq!(
        shape,
        [
            (Role::Refiner, 1),
            (Role::Refiner, 2),
            (Role::Implementer, 1)
        ]
    );
    assert!(!passed(&runs[0]));
    assert_eq!(
        runs[0].stop_cause,
        Some(StopCause::Failed { exit_code: None })
    );
    assert_eq!(
        runs[0].verdict.as_ref().map(|v| &v["failures"][0]["check"]),
        Some(&json!("capture"))
    );
    assert!(runs[0].interrupted_at.is_none());
    assert!(passed(&runs[1]) && passed(&runs[2]), "{runs:?}");
    sb.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_refiner_whose_capture_fails_twice_blocks_the_story_naming_both_runs() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?;
    sb.l.rig
        .script(&json!({"break_clone_first": {"refiner": 2}}))?;

    until_state(&sb, &story(), "blocked").await?;
    sb.drive(3).await?;

    let runs = runs_of(&sb, &story()).await?;
    assert_eq!(runs.len(), 2, "one retry, no more: {runs:?}");
    let Cause::Blocked { run, note } = sb.l.cause(&story()).await? else {
        return Err("the story was not blocked".into());
    };
    assert_eq!(run, Some(runs[1].id));
    for r in &runs {
        assert!(note.contains(&r.id.to_string()), "{note}");
    }
    // The note says what went wrong, not only that something did.
    for r in &runs {
        assert!(note.contains(&format!("run {}: capture: ", r.id)), "{note}");
    }
    sb.finish().await
}

// A host that cannot capture costs time: no retry, no second run, no blocked story.
// AC: TU-05.4, TU-05.1
#[tokio::test]
async fn captures_that_fail_on_loom_s_side_cost_the_story_nothing() -> Res<()> {
    let sb = Sandbox::broken_for(&ONLY_THE_STORY, 2).await?;
    sb.drive_until("the refiner ended", async |s| {
        Ok(runs_of(s, &story())
            .await?
            .iter()
            .any(|r| r.ended_at.is_some()))
    })
    .await?;
    for _ in 0..2 {
        sb.drive(1).await?;
        assert_eq!(sb.l.state(&story()).await?, "refining");
    }

    until_state(&sb, &story(), "in-review").await?;

    let runs = runs_of(&sb, &story()).await?;
    let shape: Vec<_> = runs.iter().map(|r| (r.role, r.attempt)).collect();
    assert_eq!(shape, [(Role::Refiner, 1), (Role::Implementer, 1)]);
    assert!(runs.iter().all(passed), "{runs:?}");
    assert!(runs.iter().all(|r| r.closed_at.is_some()), "{runs:?}");
    sb.finish().await
}

/// Nothing of `run` is left in the data directory.
fn nothing_left(sb: &Sandbox, run: RunId) {
    for what in ["runs", "captures"] {
        let left = sb.l.rig.world.data.join(what).join(run.to_string());
        assert!(!left.exists(), "{}", left.display());
    }
}

// Paid work is done once: GitHub is away when the implementer is judged, and the run waits for it,
// over a restart too.
// AC: TU-05.4, TU-05.1
#[tokio::test]
async fn an_implementer_is_judged_once_github_is_back_and_not_run_again() -> Res<()> {
    for restart in [false, true] {
        let mut sb = Sandbox::new(&ONLY_THE_STORY).await?;
        until_state(&sb, &story(), "refined").await?;
        sb.l.rig.fail_views(1000)?;
        sb.drive(4).await?;
        let runs = runs_of(&sb, &story()).await?;
        assert_eq!(runs.len(), 2);
        let run = runs[1].id;
        assert!(runs[1].captured_at.is_some() && runs[1].verdict.is_none());
        assert_eq!(sb.l.state(&story()).await?, "implementing");

        if restart {
            sb.restart().await?;
            let capture = sb.l.rig.world.data.join("captures").join(run.to_string());
            assert!(capture.join("run.bundle").is_file(), "the sweep kept it");
        }
        sb.l.rig.fail_views(0)?;
        until_state(&sb, &story(), "in-review").await?;

        let runs = runs_of(&sb, &story()).await?;
        assert_eq!(runs.len(), 2, "{runs:?}");
        assert!(runs.iter().all(passed), "{runs:?}");
        assert_eq!(sb.l.gh_calls_of("pr create")?.len(), 1);
        nothing_left(&sb, run);
        sb.finish().await?;
    }
    Ok(())
}

// The same before the capture: the sweep keeps the clone.
// AC: TU-05.4
#[tokio::test]
async fn a_refiner_that_was_not_captured_before_a_restart_is_refined_without_another_run() -> Res<()>
{
    let mut sb = Sandbox::broken_for(&ONLY_THE_STORY, usize::MAX).await?;
    sb.drive(4).await?;
    let run = runs_of(&sb, &story()).await?[0].id;
    assert_eq!(sb.l.state(&story()).await?, "refining");

    sb.restart().await?;
    assert!(sb.l.run_dir(run).join("work").is_dir(), "the sweep kept it");
    until_state(&sb, &story(), "refined").await?;

    let runs = runs_of(&sb, &story()).await?;
    assert_eq!(runs.iter().map(|r| r.id).collect::<Vec<_>>(), [run]);
    assert!(passed(&runs[0]) && runs[0].closed_at.is_some());
    nothing_left(&sb, run);
    sb.finish().await
}

// The crash comes between the capture and the verdict of a slicer: a second one would hand out other
// keys for the same stories.
// AC: TU-05.6, TU-05.4
#[tokio::test]
async fn a_slicer_s_verdict_that_a_restart_interrupts_gives_one_run_and_one_pull_request() -> Res<()>
{
    let mut sb = Sandbox::new(&ONLY_THE_BARE_EPIC).await?;
    let epic = Sandbox::epic(BARE_EPIC, "sandbox");
    sb.l.lose_verdicts(true).await?;
    sb.drive_until("the slicer captured", async |s| {
        Ok(runs_of(s, &epic)
            .await?
            .iter()
            .any(|r| r.captured_at.is_some()))
    })
    .await?;
    sb.l.lose_verdicts(false).await?;

    sb.restart().await?;
    until_state(&sb, &epic, "active").await?;

    let runs = runs_of(&sb, &epic).await?;
    assert_eq!(runs.len(), 1, "{runs:?}");
    assert!(passed(&runs[0]));
    assert_eq!(prs_of(&sb, &epic).await?.len(), 1);
    assert_eq!(sb.l.gh_calls_of("pr create")?.len(), 1);
    nothing_left(&sb, runs[0].id);
    sb.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn an_implementer_that_fails_once_is_retried_in_a_new_clone_and_passes() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?;
    // The first implementer pushes its branch and opens its PR, then fails.
    sb.l.rig
        .script(&json!({"fail_after_first": {"implementer": 1}}))?;

    until_state(&sb, &story(), "in-review").await?;

    let runs = runs_of(&sb, &story()).await?;
    let shape: Vec<_> = runs.iter().map(|r| (r.role, r.attempt)).collect();
    assert_eq!(
        shape,
        [
            (Role::Refiner, 1),
            (Role::Implementer, 1),
            (Role::Implementer, 2)
        ]
    );
    assert!(!passed(&runs[1]));
    assert!(passed(&runs[0]) && passed(&runs[2]), "{runs:?}");
    // The retry started where the refiner ended.
    assert_eq!(
        runs[2].base_commit,
        runs[0].head_commit.clone().unwrap_or_default()
    );
    clones_differ(&sb, &runs[1], &runs[2]);
    assert_eq!(prs_of(&sb, &story()).await?.len(), 1);
    // The failed attempt's PR was closed with a comment naming its run (R-f).
    let closes = sb.l.gh_calls_of("pr close")?;
    assert_eq!(closes.len(), 1, "{closes:?}");
    let failed_pr = &closes[0][2];
    let comments = sb.l.comments()?;
    let comment = comments.first().ok_or("no comment")?;
    assert!(comment.contains(&runs[1].id.to_string()), "{comment}");
    assert_eq!(sb.gh_pr(failed_pr.parse()?)?["state"], "CLOSED");
    let open = prs_of(&sb, &story()).await?;
    assert_ne!(open[0].number.to_string(), *failed_pr);
    // The branch was reset to the refined commit with a lease: the failed attempt's commit is
    // not in the story branch the retry pushed.
    let gone = sb.gh_pr(failed_pr.parse()?)?;
    let failed_head = gone["headRefOid"].as_str().ok_or("no head")?;
    let branch = format!("refs/heads/story/{STORY}");
    let reachable = git(&sb.component, &["branch", "--contains", failed_head]);
    assert!(
        reachable
            .as_deref()
            .is_ok_and(|b| !b.contains(&format!("story/{STORY}"))),
        "{reachable:?}"
    );
    let tip = git(&sb.component, &["rev-parse", &branch])?;
    assert_eq!(Some(tip), runs[2].head_commit);
    sb.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn an_implementer_that_fails_twice_blocks_the_story_naming_both_runs() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?;
    sb.l.rig.script(&Sandbox::fail_first("implementer", 2))?;

    until_state(&sb, &story(), "blocked").await?;
    sb.drive(3).await?;

    let runs = runs_of(&sb, &story()).await?;
    let roles: Vec<_> = runs.iter().map(|r| r.role).collect();
    assert_eq!(roles, [Role::Refiner, Role::Implementer, Role::Implementer]);
    assert!(passed(&runs[0]) && !passed(&runs[1]) && !passed(&runs[2]));
    let Cause::Blocked { run, note } = sb.l.cause(&story()).await? else {
        return Err("the story was not blocked".into());
    };
    assert_eq!(run, Some(runs[2].id));
    for r in &runs[1..] {
        assert!(note.contains(&r.id.to_string()), "{note}");
    }
    assert!(note.contains("implementer"), "{note}");
    assert_eq!(prs_of(&sb, &story()).await?.len(), 0);
    sb.finish().await
}

/// Drives the story to review under `script`; exactly the runs `roles` (role, attempt) led there.
async fn reviewed_after(script: &Value, roles: &[(Role, u8)]) -> Res<(Sandbox, Vec<RunRow>)> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?;
    sb.l.rig.script(script)?;
    until_state(&sb, &story(), "in-review").await?;
    let runs = runs_of(&sb, &story()).await?;
    let shape: Vec<_> = runs.iter().map(|r| (r.role, r.attempt)).collect();
    assert_eq!(shape, roles, "{runs:?}");
    Ok((sb, runs))
}

/// A refiner, an implementer that fails and its retry.
const IMPLEMENTER_TWICE: [(Role, u8); 3] = [
    (Role::Refiner, 1),
    (Role::Implementer, 1),
    (Role::Implementer, 2),
];

// What the run pushed is Loom's own, also when no capture says so (R-y, R-f).
// AC: TU-05.4
#[tokio::test]
async fn an_implementer_whose_capture_fails_after_its_push_is_retried() -> Res<()> {
    let script = json!({"break_clone_first": {"implementer": 1}});
    let (sb, runs) = reviewed_after(&script, &IMPLEMENTER_TWICE).await?;
    assert_eq!(runs[1].head_commit, None);
    assert_eq!(Some(&runs[2].base_commit), runs[0].head_commit.as_ref());
    sb.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn an_implementer_that_committed_after_its_push_is_retried() -> Res<()> {
    let script = json!({"rewrite_first": {"implementer": 1}});
    let (sb, runs) = reviewed_after(&script, &IMPLEMENTER_TWICE).await?;
    assert_eq!(Some(&runs[2].base_commit), runs[0].head_commit.as_ref());
    sb.finish().await
}

// A refiner has the credentials to push, though Loom does it. What it pushed and then rewrote does
// not hold back its checked work.
// AC: TU-05.1
#[tokio::test]
async fn a_refiner_that_pushed_and_then_rewrote_its_branch_is_refined_at_its_checked_head()
-> Res<()> {
    let script = json!({"push_first": {"refiner": 1}, "rewrite_first": {"refiner": 1}});
    let roles = [(Role::Refiner, 1), (Role::Implementer, 1)];
    let (sb, runs) = reviewed_after(&script, &roles).await?;
    assert_eq!(Some(&runs[1].base_commit), runs[0].head_commit.as_ref());
    sb.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_refiner_s_retry_does_not_start_from_what_the_failed_one_pushed() -> Res<()> {
    let script = json!({"push_first": {"refiner": 1}, "fail_after_first": {"refiner": 1}});
    let roles = [
        (Role::Refiner, 1),
        (Role::Refiner, 2),
        (Role::Implementer, 1),
    ];
    let (sb, runs) = reviewed_after(&script, &roles).await?;
    assert_eq!(runs[1].base_commit, runs[0].base_commit);
    sb.finish().await
}

/// The story is blocked over the person's commit `sha`, which is still the tip of the story branch,
/// and nothing ran after `runs` runs.
async fn kept_and_blocked(sb: &Sandbox, sha: &str, runs: usize) -> Res<()> {
    until_state(sb, &story(), "blocked").await?;
    sb.drive(3).await?;
    let branch = format!("refs/heads/story/{STORY}");
    assert_eq!(git(&sb.component, &["rev-parse", &branch])?, sha);
    let Cause::Blocked { note, .. } = sb.l.cause(&story()).await? else {
        return Err("the story was not blocked".into());
    };
    assert!(note.contains(sha), "{note}");
    assert_eq!(runs_of(sb, &story()).await?.len(), runs);
    Ok(())
}

/// The commit a person pushed to the story branch during a run (the fake worker's `person_first`).
fn person_s_commit(sb: &Sandbox) -> Res<String> {
    let all = git(&sb.component, &["log", "--all", "--format=%H %s"])?;
    all.lines()
        .find_map(|l| l.strip_suffix(" docs: a person's note"))
        .map(str::to_owned)
        .ok_or_else(|| "nobody pushed".into())
}

// AC: TU-05.4
#[tokio::test]
async fn a_commit_a_person_pushed_during_a_run_that_was_not_captured_is_not_overwritten() -> Res<()>
{
    let sb = Sandbox::new(&ONLY_THE_STORY).await?;
    sb.l.rig.script(
        &json!({"person_first": {"implementer": 1}, "break_clone_first": {"implementer": 1}}),
    )?;
    until_state(&sb, &story(), "blocked").await?;
    let theirs = person_s_commit(&sb)?;
    kept_and_blocked(&sb, &theirs, 2).await?;
    sb.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_commit_a_person_pushed_before_a_run_that_fails_is_not_overwritten() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?;
    until_state(&sb, &story(), "refined").await?;
    let branch = format!("story/{STORY}");
    let work = sb.l.rig.world.file("person");
    let url = sb.component.display().to_string();
    git(
        sb.l.rig.world.tmp.path(),
        &["clone", "-q", "--branch", &branch, &url, "person"],
    )?;
    std::fs::write(work.join("note.txt"), "a note")?;
    git(&work, &["add", "-A"])?;
    git(&work, &["commit", "-q", "-m", "docs: a person's note"])?;
    git(&work, &["push", "-q", "origin", "HEAD"])?;
    let theirs = git(&work, &["rev-parse", "HEAD"])?;
    sb.l.rig.script(&Sandbox::fail_first("implementer", 1))?;

    kept_and_blocked(&sb, &theirs, 2).await?;

    // The run started from it, and that makes it no commit of the run's.
    assert_eq!(runs_of(&sb, &story()).await?[1].base_commit, theirs);
    sb.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_commit_a_person_pushed_onto_a_refiner_s_own_push_is_not_overwritten() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?;
    sb.l.rig.script(&json!({
        "push_first": {"refiner": 1},
        "person_first": {"refiner": 1},
        "rewrite_first": {"refiner": 1},
    }))?;
    until_state(&sb, &story(), "blocked").await?;
    let theirs = person_s_commit(&sb)?;
    kept_and_blocked(&sb, &theirs, 1).await?;
    sb.finish().await
}

// The other side: what is on the default branch is not lost by a reset of the story branch.
// AC: TU-05.4
#[tokio::test]
async fn an_implementer_that_merged_main_and_then_failed_is_retried() -> Res<()> {
    let script = json!({"main_moves": true, "fail_after_first": {"implementer": 1}});
    let (sb, runs) = reviewed_after(&script, &IMPLEMENTER_TWICE).await?;
    assert_eq!(Some(&runs[2].base_commit), runs[0].head_commit.as_ref());
    sb.finish().await
}

/// The assistant texts and the message ids of a stored transcript, and its session id.
fn transcript(raw: &[u8]) -> (Vec<String>, Vec<String>, Vec<String>) {
    let (mut texts, mut ids, mut sessions) = (Vec::new(), Vec::new(), Vec::new());
    for line in String::from_utf8_lossy(raw).lines() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(session) = value["session_id"].as_str() {
            sessions.push(session.to_owned());
        }
        if value["type"] == "assistant" {
            if let Some(id) = value["message"]["id"].as_str() {
                ids.push(id.to_owned());
            }
            for part in value["message"]["content"].as_array().into_iter().flatten() {
                if let Some(text) = part["text"].as_str() {
                    texts.push(text.to_owned());
                }
            }
        }
    }
    (texts, ids, sessions)
}

// AC: TU-05.5
#[tokio::test]
async fn the_implementer_holds_nothing_of_the_refiners_messages() -> Res<()> {
    let sb = in_review().await?;
    let runs = runs_of(&sb, &story()).await?;
    let (refiner, implementer) = (&runs[0], &runs[1]);
    assert_eq!(
        (refiner.role, implementer.role),
        (Role::Refiner, Role::Implementer)
    );
    assert_ne!(refiner.id, implementer.id);

    // What the refiner said, and what identifies its conversation.
    let raw = PgRawStreamStore::new(sb.l.rig.db.pool().clone());
    let refiner_out = raw.read(refiner.id, StreamKind::Stdout).await?;
    let (texts, message_ids, sessions) = transcript(&refiner_out);
    assert!(texts.len() >= 2 && !message_ids.is_empty() && !sessions.is_empty());

    // The implementer's stored prompt, brief and mounts hold none of it.
    let stored = format!(
        "{}\n{}\n{:?}",
        implementer.inputs.prompt,
        serde_json::to_string(&implementer.inputs.brief)?,
        implementer.inputs.mounts
    );
    for secret in texts.iter().chain(&sessions).chain(&message_ids) {
        assert!(!stored.contains(secret.as_str()), "{secret:?} in {stored}");
    }
    assert!(!stored.contains(&refiner.inputs.prompt));
    assert_ne!(implementer.inputs.prompt, refiner.inputs.prompt);
    // The brief names the story's runs, which is all it knows of the refiner's.
    assert_eq!(
        implementer.inputs.brief.story_runs,
        [refiner.id, implementer.id]
    );
    // `inputs.mounts` holds (path, hash) pairs, not files: the hash only shows the two runs'
    // planning copies differ. The proof of "story and directives only" is `plan_files` below.
    let plan_hash = |run: &RunRow| {
        run.inputs
            .mounts
            .iter()
            .find(|(path, _)| path == "/plan")
            .map(|(_, hash)| hash.clone())
    };
    assert!(plan_hash(implementer).is_some());
    assert_ne!(plan_hash(implementer), plan_hash(refiner));

    // Its planning copy is the story and the directives only, as its run record says (the
    // files Loom copied, each with its hash), not as the worker reports it.
    let files = &implementer.inputs.plan_files;
    assert_ne!(files.len(), 0);
    for (file, hash) in files {
        assert!(
            file.ends_with("story-greet-by-name.md") || file.contains("directives/"),
            "{file} is neither the story nor a directive"
        );
        assert_eq!(hash.len(), 64, "{file}");
    }
    assert!(
        files
            .iter()
            .any(|(f, _)| f.ends_with("story-greet-by-name.md"))
    );
    assert!(files.iter().any(|(f, _)| f.contains("directives/")));
    // The refiner read more (its epic, at least); the story it read is the same file.
    let refiner_files = &refiner.inputs.plan_files;
    assert!(refiner_files.len() > files.len(), "{refiner_files:?}");
    let story_of = |files: &[(String, String)]| {
        files
            .iter()
            .find(|(f, _)| f.ends_with("story-greet-by-name.md"))
            .cloned()
    };
    assert_eq!(story_of(refiner_files), story_of(files));
    // The worker saw the same files Loom recorded.
    let report = sb.l.rig.report()?;
    assert_eq!(report["role"], "implementer");
    let seen: BTreeSet<String> = serde_json::from_value(report["plan_files"].clone())?;
    let recorded: BTreeSet<String> = files.iter().map(|(f, _)| f.clone()).collect();
    assert_eq!(seen, recorded);

    // Its raw stream holds none of the refiner's message ids or its session.
    for stream in [StreamKind::Stdout, StreamKind::Stderr] {
        let text = String::from_utf8_lossy(&raw.read(implementer.id, stream).await?).into_owned();
        for id in message_ids.iter().chain(&sessions) {
            assert!(
                !text.contains(id.as_str()),
                "{id} in the implementer's {stream:?}"
            );
        }
    }
    let (_, own_ids, own_sessions) =
        transcript(&raw.read(implementer.id, StreamKind::Stdout).await?);
    assert!(!own_ids.is_empty() && !own_sessions.is_empty());
    assert!(own_ids.iter().all(|id| !message_ids.contains(id)));
    sb.finish().await
}

/// Every `gh` call of the loop names its repository and runs in Loom's own folder, and the calls on
/// the planning repo carry the planning token, the others the workers' token (decision 0058).
#[tokio::test]
async fn every_gh_call_names_its_repo_and_carries_that_repos_token() -> Res<()> {
    let sb = Sandbox::new(&[BACKLOG_FILE, REVIEW]).await?;
    let epic = Sandbox::epic(BARE_EPIC, "sandbox");
    sb.drive_until("the story in review and the bare epic active", async |s| {
        Ok(s.l.state(&story()).await? == "in-review" && s.l.state(&epic).await? == "active")
    })
    .await?;

    let log = std::fs::read_to_string(sb.l.rig.world.file("gh-calls.jsonl"))?;
    let home = sb.l.deps.gh.home().to_owned();
    let (mut planning, mut component) = (0, 0);
    for line in log.lines() {
        let call: Value = serde_json::from_str(line)?;
        let argv: Vec<String> = serde_json::from_value(call["argv"].clone())?;
        // `gh api` names the repository in the path, every other command with `--repo`.
        let repo = if argv[0] == "api" {
            argv[3]
                .strip_prefix("repos/")
                .and_then(|p| p.split_once("/pulls/"))
                .map(|(r, _)| r)
        } else {
            let at = argv.iter().position(|a| a == "--repo");
            at.map(|at| argv[at + 1].as_str())
        };
        let Some(repo) = repo else {
            // The worker's own `gh pr create`, in its clone, with its own token.
            assert_ne!(
                call["cwd"].as_str().map(std::path::Path::new),
                Some(home.as_path())
            );
            continue;
        };
        let cwd = std::fs::canonicalize(call["cwd"].as_str().ok_or("no cwd")?)?;
        assert_eq!(cwd, std::fs::canonicalize(&home)?, "{argv:?}");
        let token = if repo == crate::sandbox::PLANNING_SLUG {
            planning += 1;
            crate::loop_world::GH_PLANNING_TOKEN
        } else {
            component += 1;
            crate::loop_world::GH_TOKEN
        };
        assert_eq!(call["gh_token"], token, "{argv:?}");
    }
    assert!(planning > 0 && component > 0, "{planning} {component}");
    sb.finish().await
}

/// `loom plan check` on a fresh clone of the planning remote's `main`.
fn plan_check_of(sb: &Sandbox, name: &str) -> Res<()> {
    let world = &sb.l.rig.world;
    git(
        world.tmp.path(),
        &[
            "clone",
            "-q",
            &world.planning_remote.display().to_string(),
            name,
        ],
    )?;
    let out = Command::new(env!("CARGO_BIN_EXE_loom"))
        .args(["plan", "check"])
        .arg(world.file(name))
        .output()?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    Ok(())
}

/// How many times the epic was taken in: its moves into `intake`.
async fn intakes(sb: &Sandbox, epic: &ItemRef) -> Res<usize> {
    Ok(history(sb, epic)
        .await?
        .iter()
        .filter(|s| *s == "intake")
        .count())
}

/// The stories of `epic` the state store knows.
async fn stories_of(sb: &Sandbox, epic: &str) -> Res<Vec<ItemRef>> {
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
        .collect())
}

/// The stored verdict on the slicing pull request: the stand-in's, recorded before any merge.
async fn slicing_verdict(sb: &Sandbox, number: u64) -> Res<loom_store::verdicts::StoredSlicing> {
    sb.l.deps
        .stores
        .verdicts
        .slicing(crate::sandbox::PLANNING_SLUG, number)
        .await?
        .ok_or_else(|| "the slicing PR has no recorded verdict".into())
}

/// The slicing branch of an epic, in the planning remote.
fn has_slicing_branch(sb: &Sandbox, epic: &str) -> bool {
    crate::loop_world::has_branch(
        &sb.l.rig.world.planning_remote,
        &format!("loom/slice-{epic}"),
    )
}

// AC: TU-05.6
#[tokio::test]
async fn an_auto_epic_is_sliced_and_merged_by_loom_and_becomes_active() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BARE_EPIC).await?;
    let epic = Sandbox::epic(BARE_EPIC, "sandbox");

    until_state(&sb, &epic, "active").await?;

    // A slicer run, a branch and a PR in the planning remote, merged by Loom (`gh pr merge`).
    let runs = runs_of(&sb, &epic).await?;
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].role, Role::Slicer);
    assert!(passed(&runs[0]), "{runs:?}");
    assert!(has_slicing_branch(&sb, BARE_EPIC));
    let prs = prs_of(&sb, &epic).await?;
    assert_eq!(prs.len(), 1, "{prs:?}");
    assert_eq!(prs[0].repo, crate::sandbox::PLANNING_SLUG);
    let pr = sb.gh_pr(prs[0].number)?;
    assert_eq!(pr["state"], "MERGED");
    assert_eq!(pr["headRefName"], format!("loom/slice-{BARE_EPIC}"));
    let merges = sb.l.gh_calls_of("pr merge")?;
    assert_eq!(merges.len(), 1, "{merges:?}");
    assert!(merges[0].contains(&"--squash".to_owned()));
    // The decider approved it first: a merge is only recorded on a verdict, and Loom's merge
    // commit is recorded after it.
    let verdict = slicing_verdict(&sb, prs[0].number).await?;
    assert_eq!(
        verdict.verdict,
        loom_core::decider::SlicingVerdict::Approved
    );
    assert_ne!(verdict.commits.len(), 0, "Loom's merge was recorded");
    // Keys are assigned and `loom plan check` is clean on what the merge made of `main`.
    plan_check_of(&sb, "planning-main")?;
    // The stories reached `queued` and went on; the epic was taken in once: no new intake.
    let stories = stories_of(&sb, BARE_EPIC).await?;
    assert_eq!(stories.len(), 2, "{stories:?}");
    for story in &stories {
        assert_eq!(history(&sb, story).await?[0], "queued");
    }
    assert_eq!(history(&sb, &epic).await?, ["intake", "slicing", "active"]);
    sb.drive(3).await?;
    assert_eq!(intakes(&sb, &epic).await?, 1);
    assert_eq!(runs_of(&sb, &epic).await?.len(), 1, "no second slicer run");
    // Jann rewords one of its stories: the story's text is not the epic's content (R-q), so the
    // active epic does not go back to intake.
    let tickets = format!("{WITHOUT_STORIES}/tickets/");
    let files = git(
        &sb.l.rig.world.planning_remote,
        &["ls-tree", "-r", "--name-only", "main", "--", &tickets],
    )?;
    let story_file = files
        .lines()
        .find(|f| f.contains("/story-"))
        .ok_or("no story file")?;
    sb.jann_edits(story_file, |text| {
        format!("{text}\nOne more line by Jann.\n")
    })?;
    sb.drive(3).await?;
    assert_eq!(
        intakes(&sb, &epic).await?,
        1,
        "a story's text sent the epic back"
    );
    assert_eq!(sb.l.state(&epic).await?, "active");
    sb.finish().await
}

/// The timer of a running loop that a test waits for.
const SHORT_POLL: Duration = Duration::from_millis(500);

// The kit's slicer writes no `loom` key into a story: the ready epic makes it ready (P01 §5.4).
// AC: TU-05.6
#[tokio::test]
async fn a_sliced_story_without_a_mark_reaches_its_refiner_in_the_running_loop() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BARE_EPIC).await?;

    sb.run_until(SHORT_POLL, "a refiner run of a sliced story", async |s| {
        for story in stories_of(s, BARE_EPIC).await? {
            if !s.l.runs(&story).await?.is_empty() {
                return Ok(true);
            }
        }
        Ok(false)
    })
    .await?;

    let tickets = format!("{WITHOUT_STORIES}/tickets/story-first.md");
    let first = Sandbox::show(&sb.l.rig.world.planning_remote, "main", &tickets)?;
    assert!(!first.contains("loom:"), "{first}");
    sb.finish().await
}

// Loom's own merge is no change by Jann, also for the pass that its end wakes: nothing here polls
// but the steps, as the timer is an hour away.
// AC: TU-05.6
#[tokio::test]
async fn the_running_loop_takes_a_sliced_epic_in_once_and_queues_its_stories() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BARE_EPIC).await?;
    let epic = Sandbox::epic(BARE_EPIC, "sandbox");

    sb.run_until(
        Duration::from_secs(3600),
        "a sliced story in review",
        async |s| {
            for story in stories_of(s, BARE_EPIC).await? {
                if s.l.state(&story).await? == "in-review" {
                    return Ok(true);
                }
            }
            Ok(false)
        },
    )
    .await?;

    assert_eq!(history(&sb, &epic).await?, ["intake", "slicing", "active"]);
    assert_eq!(runs_of(&sb, &epic).await?.len(), 1);
    assert_eq!(stories_of(&sb, BARE_EPIC).await?.len(), 2);
    sb.finish().await
}

// The leftovers of the slicing before (its open PR, its branch) are cleaned up before the first
// slicer of a new one, which would start on the rejected branch otherwise and never get a PR.
// AC: TU-05.6
#[tokio::test]
async fn an_epic_edited_after_an_escalated_slicing_is_sliced_again_with_one_new_run() -> Res<()> {
    let escalated = loom_core::decider::SlicingVerdict::Escalated {
        reason: "Jann decides".into(),
    };
    let decider = Arc::new(crate::Custom {
        first_slicing: std::sync::Mutex::new(Some(escalated)),
        ..crate::Custom::default()
    });
    let sb = Sandbox::deciding(&ONLY_THE_BARE_EPIC, decider).await?;
    let epic = Sandbox::epic(BARE_EPIC, "sandbox");
    until_state(&sb, &epic, "blocked").await?;
    let old = prs_of(&sb, &epic).await?[0].clone();
    assert_eq!(sb.gh_pr(old.number)?["state"], "OPEN");

    // Jann answers with an edit of the epic.
    let file = format!("{WITHOUT_STORIES}/epic-farewell.md");
    sb.jann_edits(&file, |text| {
        format!(
            "{text}
A clearer requirement.
"
        )
    })?;
    until_state(&sb, &epic, "active").await?;

    let runs = runs_of(&sb, &epic).await?;
    assert_eq!(runs.len(), 1, "one slicer since the new intake: {runs:?}");
    assert!(passed(&runs[0]), "{runs:?}");
    let prs = prs_of(&sb, &epic).await?;
    assert_eq!(prs.len(), 2, "{prs:?}");
    assert_eq!(prs[1].run, runs[0].id);
    assert_eq!(sb.gh_pr(prs[1].number)?["state"], "MERGED");
    assert_eq!(sb.gh_pr(old.number)?["state"], "CLOSED");
    assert_eq!(intakes(&sb, &epic).await?, 2);
    sb.finish().await
}

// AC: TU-05.6
#[tokio::test]
async fn a_review_epic_waits_for_jann_and_becomes_active_after_his_merge() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_REVIEW_EPIC).await?;
    let epic = Sandbox::epic(REVIEW_EPIC, "sandbox-review");

    // The slicer runs and the PR is opened and reviewed; then the loop waits.
    sb.drive_until("the slicing PR", async |s| {
        Ok(!prs_of(s, &epic).await?.is_empty())
    })
    .await?;
    sb.drive(6).await?;

    let prs = prs_of(&sb, &epic).await?;
    assert_eq!(prs.len(), 1, "{prs:?}");
    let number = prs[0].number;
    assert_eq!(sb.gh_pr(number)?["state"], "OPEN");
    assert_eq!(sb.l.state(&epic).await?, "slicing");
    assert!(
        sb.l.gh_calls_of("pr merge")?.is_empty(),
        "Loom does not merge a review epic's PR"
    );
    assert!(has_slicing_branch(&sb, REVIEW_EPIC));
    // The decider approved the PR; still nothing merged, nobody merges but Jann.
    let verdict = slicing_verdict(&sb, number).await?;
    assert_eq!(
        verdict.verdict,
        loom_core::decider::SlicingVerdict::Approved
    );
    assert_eq!(verdict.commits.len(), 0, "no merge before Jann's");
    assert_eq!(stories_of(&sb, REVIEW_EPIC).await?.len(), 0);

    // Jann merges it; the fake remote shows it, and the loop sees it.
    sb.jann_merges(number)?;
    until_state(&sb, &epic, "active").await?;

    assert_eq!(history(&sb, &epic).await?, ["intake", "slicing", "active"]);
    assert_eq!(stories_of(&sb, REVIEW_EPIC).await?.len(), 2);
    sb.drive(3).await?;
    assert_eq!(intakes(&sb, &epic).await?, 1, "no new intake");
    assert_eq!(runs_of(&sb, &epic).await?.len(), 1);
    assert_eq!(sb.l.gh_calls_of("pr merge")?.len(), 0);
    plan_check_of(&sb, "planning-main")?;
    sb.finish().await
}

#[tokio::test]
async fn janns_edit_of_an_epic_during_its_slicing_is_not_lost_behind_the_merge() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_REVIEW_EPIC).await?;
    let epic = Sandbox::epic(REVIEW_EPIC, "sandbox-review");
    sb.drive_until("the slicing PR", async |s| {
        Ok(!prs_of(s, &epic).await?.is_empty())
    })
    .await?;
    let number = prs_of(&sb, &epic).await?[0].number;

    // While the PR waits, Jann changes the epic's own file on `main`, then merges the PR.
    let epic_file = format!("{REVIEW}/initiative-review/tickets/epic-welcome/epic-welcome.md");
    sb.jann_edits(&epic_file, |text| {
        format!("{text}\nA new requirement by Jann.\n")
    })?;
    sb.jann_merges(number)?;
    until_state(&sb, &epic, "active").await?;

    // The merge is Loom's, the edit is Jann's: the epic goes back to intake for it.
    sb.drive_until("a second intake", async |s| {
        Ok(intakes(s, &epic).await? == 2)
    })
    .await?;
    assert_eq!(
        &history(&sb, &epic).await?[..3],
        ["intake", "slicing", "active"]
    );
    sb.finish().await
}

// AC: TU-05.1
/// The planning fixture itself passes `loom plan check`, with its repositories filled in.
#[test]
fn the_sandbox_planning_fixture_passes_loom_plan_check() -> Res<()> {
    let tmp = tempfile::tempdir()?;
    let planning = tmp.path().join("planning");
    crate::sandbox::planning_fixture(&planning, "/remotes")?;
    let out = Command::new(env!("CARGO_BIN_EXE_loom"))
        .args(["plan", "check"])
        .arg(&planning)
        .output()?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    Ok(())
}
