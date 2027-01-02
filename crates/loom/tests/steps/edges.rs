//! The edges of the steps: what a restart, a refusing remote, a moved branch or a missing record does.
//! Part of the `steps` test binary (included from `steps.rs`, which holds the helpers).

use std::fs;
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use loom::poll::PlanningClone;
use loom::reconciler::{PollSource, no_sweep};
use loom::step::{
    ComponentRepo, ComponentRepos, PlanningRepos, Remote, RoleCaps, StepError, execute,
};
use loom_core::kit::Role;
use loom_core::reconcile::Step;
use loom_core::run::RunId;
use loom_core::state::{Cause, StoryState, Target};
use loom_store::runs::PrState;
use serde_json::json;

use crate::loop_world::{COMPONENT_SLUG, Loop, PLANNING_SLUG, has_branch, tip};
use crate::world::{MAIN, Res, failing, git};
use crate::{Custom, failed_implementer, finished, implemented, refined, sliced, start, step};

#[tokio::test]
async fn a_component_s_repository_is_read_from_its_component_toml() -> Res<()> {
    let l = Loop::new().await?;
    let clone = l.deps.poller.config().clone.clone();
    let repos = PlanningRepos::new(PlanningClone::at(clone.clone()));

    let web = repos.find("web").await?;

    assert_eq!(
        web,
        ComponentRepo {
            url: "git@example.com:shop/web.git".into(),
            default_branch: MAIN.into(),
            slug: "shop/web".into(),
        }
    );
    let unknown = repos.find("nope").await;
    assert!(
        matches!(unknown, Err(StepError::Component { .. })),
        "{unknown:?}"
    );
    // A repository URL that names no owner is no repository `gh` can reach.
    let toml = clone.join("components/web/component.toml");
    let text = fs::read_to_string(&toml)?;
    fs::write(&toml, text.replace("git@example.com:shop/web.git", "web"))?;
    let bad = repos.find("web").await;
    assert!(matches!(bad, Err(StepError::Component { .. })), "{bad:?}");
    fs::remove_file(&toml)?;
    let none = repos.find("web").await;
    assert!(matches!(none, Err(StepError::Component { .. })), "{none:?}");
    let unreadable = PlanningRepos::new(PlanningClone::at(clone.join("missing")))
        .find("web")
        .await;
    assert!(
        matches!(unreadable, Err(StepError::Plan(_))),
        "{unreadable:?}"
    );
    l.finish().await
}

#[tokio::test]
async fn the_caps_of_each_role_and_the_debug_output_show_no_secrets() -> Res<()> {
    let l = Loop::new().await?;
    let spend = |usd| loom_run::caps::Caps {
        spend_usd: Some(usd),
        ..Default::default()
    };
    let caps = RoleCaps {
        refiner: spend(1.0),
        implementer: spend(2.0),
        slicer: spend(3.0),
    };
    let by_role = [Role::Refiner, Role::Implementer, Role::Slicer].map(|r| caps.of(r).spend_usd);
    assert_eq!(by_role, [Some(1.0), Some(2.0), Some(3.0)]);
    let shown = format!("{:?} {:?}", l.deps, Remote::with_token_var("THE_VAR"));
    assert!(
        shown.contains("THE_VAR") && shown.contains("shop/planning"),
        "{shown}"
    );
    l.finish().await
}

#[tokio::test]
async fn a_retry_of_a_run_without_a_record_is_an_error() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;

    let none = step(
        &l,
        Step::Retry {
            item: l.story(),
            role: Role::Refiner,
            failed: RunId::new(),
        },
    )
    .await;

    assert!(matches!(none, Err(StepError::Run { .. })), "{none:?}");
    l.finish().await
}

#[tokio::test]
async fn an_implementer_retry_without_a_refined_commit_is_an_error_that_starts_no_run() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let to = [
        Target::Story(StoryState::Refining),
        Target::Story(StoryState::Refined),
    ];
    l.seed(&l.story(), &to).await?;
    l.rig.script(&failing())?;
    step(&l, start(l.story(), Role::Implementer, 1)).await?;
    let failed = l.last_run(&l.story()).await?;

    let none = step(
        &l,
        Step::Retry {
            item: l.story(),
            role: Role::Implementer,
            failed,
        },
    )
    .await;

    assert!(matches!(none, Err(StepError::Run { .. })), "{none:?}");
    assert_eq!(l.runs(&l.story()).await?.len(), 1);
    l.finish().await
}

#[tokio::test]
async fn an_attempt_that_pushed_nothing_needs_no_reset_and_one_without_a_branch_neither() -> Res<()>
{
    let l = Loop::new().await?;
    let refiner = refined(&l).await?;
    l.rig.script(&json!({"skip": ["push", "pr"]}))?;
    let first = implemented(&l).await?;
    let component = l.rig.world.component.clone();
    let head = l
        .deps
        .stores
        .runs
        .get(refiner)
        .await?
        .and_then(|r| r.head_commit)
        .ok_or("no head")?;
    assert_eq!(tip(&component, "story/SH-2"), head);
    let retry = |failed| Step::Retry {
        item: l.story(),
        role: Role::Implementer,
        failed,
    };

    // The branch is where the refiner left it: nothing to reset.
    step(&l, retry(first)).await?;

    assert_eq!(tip(&component, "story/SH-2"), head);
    let second = l.last_run(&l.story()).await?;
    assert_ne!(first, second);
    // The branch is gone from the remote: nothing to reset either.
    git(&component, &["branch", "-q", "-D", "story/SH-2"])?;
    step(&l, retry(second)).await?;
    assert_eq!(l.runs(&l.story()).await?.len(), 4);
    l.finish().await
}

#[tokio::test]
async fn a_recorded_pull_request_of_the_failed_attempt_is_marked_closed() -> Res<()> {
    let l = Loop::new().await?;
    let (_, failed) = failed_implementer(&l).await?;
    l.deps
        .stores
        .runs
        .pr(COMPONENT_SLUG, 7, &l.story(), failed)
        .await?;

    step(
        &l,
        Step::Retry {
            item: l.story(),
            role: Role::Implementer,
            failed,
        },
    )
    .await?;

    let stored = l
        .deps
        .stores
        .runs
        .pr_for(COMPONENT_SLUG, 7)
        .await?
        .ok_or("no pr")?;
    assert_eq!(stored.state, PrState::Closed);
    l.finish().await
}

/// Makes the bare repository `remote` refuse every push.
pub fn refuse_pushes(remote: &Path) -> Res<()> {
    use std::os::unix::fs::PermissionsExt;
    let hook = remote.join("hooks/pre-receive");
    fs::create_dir_all(remote.join("hooks"))?;
    fs::write(&hook, "#!/bin/sh\necho refused >&2\nexit 1\n")?;
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
    Ok(())
}

#[tokio::test]
async fn a_reset_that_the_remote_refuses_is_an_error_and_starts_no_run() -> Res<()> {
    let l = Loop::new().await?;
    let (_, failed) = failed_implementer(&l).await?;
    refuse_pushes(&l.rig.world.component)?;

    let refused = step(
        &l,
        Step::Retry {
            item: l.story(),
            role: Role::Implementer,
            failed,
        },
    )
    .await;

    assert!(matches!(refused, Err(StepError::Git(_))), "{refused:?}");
    assert_eq!(l.state(&l.story()).await?, "implementing");
    assert_eq!(l.runs(&l.story()).await?.len(), 2, "no run was started");
    l.finish().await
}

#[tokio::test]
async fn a_slicing_branch_that_the_remote_refuses_to_delete_is_an_error() -> Res<()> {
    let l = Loop::new().await?;
    let run = sliced(&l).await?;
    finished(&l, run).await?;
    refuse_pushes(&l.rig.world.planning_remote)?;

    let refused = step(
        &l,
        Step::Retry {
            item: l.epic(),
            role: Role::Slicer,
            failed: run,
        },
    )
    .await;

    assert!(matches!(refused, Err(StepError::Git(_))), "{refused:?}");
    assert!(has_branch(&l.rig.world.planning_remote, "loom/slice-SH-1"));
    assert_eq!(l.runs(&l.epic()).await?.len(), 1);
    l.finish().await
}

#[tokio::test]
async fn a_slicing_branch_that_moved_during_its_removal_blocks_the_epic() -> Res<()> {
    let mut l = Loop::new().await?;
    let run = sliced(&l).await?;
    finished(&l, run).await?;
    let remote = l.rig.world.planning_remote.clone();
    let other = l.rig.world.file("slice-racer");
    git(
        l.rig.world.tmp.path(),
        &["clone", "-q", &remote.display().to_string(), "slice-racer"],
    )?;
    git(&other, &["checkout", "-q", "loom/slice-SH-1"])?;
    fs::write(other.join("late.txt"), "late")?;
    git(&other, &["add", "."])?;
    git(&other, &["commit", "-q", "-m", "late"])?;
    let late = git(&other, &["rev-parse", "HEAD"])?;
    // It is pushed after Loom read the branch's tip (the first git call) and before Loom pushes
    // the deletion (the second, from the inspection repository).
    let calls = Arc::new(AtomicUsize::new(0));
    let (count, racer) = (Arc::clone(&calls), other.clone());
    l.deps.planning_remote = Remote::with_token_var("T").with_env_source(move |_| {
        if count.fetch_add(1, Ordering::SeqCst) == 1 {
            let _ = git(&racer, &["push", "-q", "origin", "loom/slice-SH-1"]);
        }
        Some("token".into())
    });

    step(
        &l,
        Step::Retry {
            item: l.epic(),
            role: Role::Slicer,
            failed: run,
        },
    )
    .await?;

    assert_eq!(tip(&remote, "loom/slice-SH-1"), late, "not deleted");
    assert_eq!(l.state(&l.epic()).await?, "blocked");
    let Cause::Blocked { note, .. } = l.cause(&l.epic()).await? else {
        return Err("not a block".into());
    };
    assert!(note.contains("moved while Loom removed it"), "{note}");
    assert!(note.contains("Loom did not overwrite it: "), "{note}");
    l.finish().await
}

// Only a run whose clone and capture are both gone is done again, before its verdict or after it, and
// that uses no retry.
// AC: TU-05.4, TU-05.6
#[tokio::test]
async fn a_slicer_whose_clone_and_capture_are_gone_starts_again_with_its_attempt() -> Res<()> {
    for judged in [false, true] {
        let l = Loop::new().await?;
        let (run, step_of) = if judged {
            let run = sliced(&l).await?;
            let item = l.epic();
            (run, Step::Finish { item, run })
        } else {
            l.slicing().await?;
            execute(&l.deps, &start(l.epic(), Role::Slicer, 1)).await?;
            let (run, item) = (l.last_run(&l.epic()).await?, l.epic());
            (run, Step::Settle { item, run })
        };
        l.rig.lose(run);

        execute(&l.deps, &step_of).await?;

        assert_eq!(l.state(&l.epic()).await?, "slicing");
        let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
        assert!(row.interrupted_at.is_some() && row.closed_at.is_some());
        assert_eq!(row.stop_cause, Some(loom_core::run::StopCause::Completed));
        let rec = crate::reconciler::reconciler(&l, l.deps.clone(), no_sweep()).await?;
        let steps = rec.pass(PollSource::Fresh).await?;
        rec.idle().await;
        let again = start(l.epic(), Role::Slicer, 1);
        assert!(steps.contains(&again), "{steps:?}");
        l.finish().await?;
    }
    Ok(())
}

// Jann moves a component to another repository, or breaks its settings, while a run of it waits for its
// verdict: the run is judged and pushed where it worked.
// AC: TU-05.4, TU-05.1
#[tokio::test]
async fn a_run_is_settled_and_finished_in_the_repository_it_was_started_in() -> Res<()> {
    let mut l = Loop::new().await?;
    l.queued().await?;
    execute(&l.deps, &start(l.story(), Role::Refiner, 1)).await?;
    let (item, run) = (l.story(), l.last_run(&l.story()).await?);
    l.deps.repos = Arc::new(PlanningRepos::new(PlanningClone::at(
        l.rig.world.file("no-such-clone"),
    )));

    let settle = Step::Settle {
        item: item.clone(),
        run,
    };
    execute(&l.deps, &settle).await?;
    execute(&l.deps, &Step::Finish { item, run }).await?;

    assert_eq!(l.state(&l.story()).await?, "refined");
    assert!(has_branch(&l.rig.world.component, "story/SH-2"));
    l.finish().await
}

#[tokio::test]
async fn an_escalated_refiner_whose_clone_is_lost_still_blocks_the_story() -> Res<()> {
    let l = Loop::with(Arc::new(Custom {
        escalate: true,
        ..Custom::default()
    }))
    .await?;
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

    // The escalation still needs a person: the story blocks, the lost checkpoint named in the
    // cause, and the finish is not asked for again.
    assert_eq!(l.state(&l.story()).await?, "blocked");
    assert!(!has_branch(&l.rig.world.component, "story/SH-2"));
    let Cause::Blocked { run: by, note } = l.cause(&l.story()).await? else {
        return Err("not blocked".into());
    };
    assert_eq!(by, Some(run));
    assert!(
        note.contains("escalated") && note.contains("lost"),
        "{note}"
    );
    l.finish().await
}

// An escalated refiner whose own clone cannot be captured has no head to push: the escalation still blocks the
// story (the finish is no error), naming the lost checkpoint.
// AC: TU-05.4
#[tokio::test]
async fn an_escalated_refiner_that_could_not_be_captured_still_blocks_the_story() -> Res<()> {
    let l = Loop::with(Arc::new(Custom {
        escalate: true,
        ..Custom::default()
    }))
    .await?;
    l.rig
        .script(&json!({"break_clone_first": {"refiner": 1}}))?;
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

    assert_eq!(l.state(&l.story()).await?, "blocked");
    let Cause::Blocked { run: by, note } = l.cause(&l.story()).await? else {
        return Err("not blocked".into());
    };
    assert_eq!(by, Some(run));
    assert!(
        note.contains("escalated") && note.contains("capture failed"),
        "{note}"
    );
    l.finish().await
}

#[tokio::test]
async fn the_loom_section_says_when_there_were_no_decisions_and_no_clone_to_read() -> Res<()> {
    let l = Loop::new().await?;
    l.rig.script(&json!({"skip": ["question"]}))?;
    refined(&l).await?;
    l.rig.script(&json!({}))?;
    let run = implemented(&l).await?;
    l.rig.lose(run);

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    let edits = l.bodies()?;
    let body = edits.first().ok_or("no body")?;
    assert!(
        body.contains(
            "- Subagent dispatches (reported by the worker, not checked by Loom): not available"
        ),
        "{body}"
    );
    assert!(
        body.contains("- Decisions made during the story:\n  - none"),
        "{body}"
    );
    assert_eq!(l.state(&l.story()).await?, "in-review");
    l.finish().await
}

#[tokio::test]
async fn a_commit_that_is_on_another_branch_is_fetched_by_its_id_for_the_reset() -> Res<()> {
    let l = Loop::new().await?;
    let component = l.rig.world.component.clone();
    let url = component.display().to_string();
    let side = l.rig.world.file("side");
    git(l.rig.world.tmp.path(), &["clone", "-q", &url, "side"])?;
    git(&side, &["checkout", "-q", "-b", "elsewhere"])?;
    fs::write(side.join("e.txt"), "e")?;
    git(&side, &["add", "."])?;
    git(&side, &["commit", "-q", "-m", "elsewhere"])?;
    git(&side, &["push", "-q", "origin", "elsewhere"])?;
    let wanted = git(&side, &["rev-parse", "HEAD"])?;
    let inspection = l.deps.driver.inspection(COMPONENT_SLUG).await?;

    Remote::ambient()
        .fetch_into(&inspection, &url, "main", &wanted)
        .await?;

    assert_eq!(
        git(inspection.path(), &["cat-file", "-t", &wanted])?,
        "commit"
    );
    // Only the objects are kept: the fetch wrote no ref.
    assert_eq!(
        git(inspection.path(), &["for-each-ref", "refs/heads/"])?,
        ""
    );
    l.finish().await
}

#[tokio::test]
async fn a_merge_commit_that_gh_prints_unreadably_is_an_error() -> Res<()> {
    let l = Loop::new().await?;
    l.gh_pr("42", &json!("not an object"))?;

    let bad = l.deps.gh.merge_commit(PLANNING_SLUG, 42).await;

    assert!(
        matches!(bad, Err(loom::github::GithubError::Unreadable { .. })),
        "{bad:?}"
    );
    l.finish().await
}

// The worker's own text is no proof of Loom's section being there.
#[tokio::test]
async fn a_worker_s_own_loom_heading_does_not_keep_loom_s_section_out() -> Res<()> {
    let l = Loop::new().await?;
    refined(&l).await?;
    let run = implemented(&l).await?;
    l.gh_pr(
        "story/SH-2",
        &json!({"number": 42, "state": "OPEN", "title": "t", "body": "## Loom\n\n- fine\n",
                "headRefName": "story/SH-2", "headRefOid": "h", "baseRefName": "main"}),
    )?;

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    let edits = l.bodies()?;
    let body = edits.last().ok_or("no body")?;
    assert!(body.contains("- Story: `SH-2`"), "{body}");
    assert!(body.contains(&format!("run={run}")), "{body}");
    l.finish().await
}

#[tokio::test]
async fn the_loom_section_counts_the_dispatches_that_were_denied() -> Res<()> {
    let l = Loop::new().await?;
    refined(&l).await?;
    let run = implemented(&l).await?;
    // The count comes from the capture's copy of the log, not from the clone.
    let captured = l.rig.captured(run).await?.ok_or("the run has no capture")?;
    let denied = loom_run::dispatch::Entry::now(
        Role::Implementer,
        loom_run::dispatch::Template::TaskReviewer,
        false,
    )?;
    let logs = captured.capture().dir.join("logs");
    fs::create_dir_all(&logs)?;
    let mut log = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(logs.join("dispatches.jsonl"))?;
    writeln!(log, "{}", serde_json::to_string(&denied)?)?;

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    let edits = l.bodies()?;
    let body = edits.first().ok_or("no body")?;
    assert!(body.contains("task-reviewer 1 allowed, 1 denied"), "{body}");
    l.finish().await
}

// Jann is faster than Loom's finish: the story is in review all the same, and the poll of its pull
// request says what he did.
// AC: TU-05.1
#[tokio::test]
async fn a_pull_request_jann_closed_or_merged_before_the_finish_still_completes_the_run() -> Res<()>
{
    for (gone, stored) in [("CLOSED", PrState::Closed), ("MERGED", PrState::Merged)] {
        let l = Loop::new().await?;
        refined(&l).await?;
        let run = implemented(&l).await?;
        let pr = json!({"number": 42, "state": gone, "title": "t", "body": "b",
                "headRefName": "story/SH-2", "headRefOid": "h", "baseRefName": "main"});
        l.gh_pr("story/SH-2", &pr)?;
        l.gh_pr("42", &pr)?;

        step(
            &l,
            Step::Finish {
                item: l.story(),
                run,
            },
        )
        .await?;

        assert_eq!(l.state(&l.story()).await?, "in-review");
        step(
            &l,
            Step::PollPr {
                item: l.story(),
                pr: 42,
            },
        )
        .await?;
        let row = l
            .deps
            .stores
            .runs
            .pr_for(COMPONENT_SLUG, 42)
            .await?
            .ok_or("no pull request is recorded")?;
        assert_eq!((row.run, row.state), (run, stored));
        l.finish().await?;
    }
    Ok(())
}

#[tokio::test]
async fn the_head_is_loom_s_own_before_the_merge_and_a_pull_request_jann_closed_is_not_merged()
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
    let head = tip(&l.rig.world.planning_remote, "loom/slice-SH-1");
    let pr = |state: &str| {
        json!({"number": 42, "state": state, "title": "t", "body": "b",
               "headRefName": "loom/slice-SH-1", "headRefOid": head,
               "baseRefName": "main"})
    };
    let merge = Step::MergeSlicing {
        epic: l.epic(),
        pr: 42,
    };

    // The merge fails on GitHub's side (no merge commit is named): the head is recorded already.
    l.gh_pr("42", &pr("OPEN"))?;
    let unnamed = step(&l, merge.clone()).await;
    assert!(
        matches!(unnamed, Err(StepError::NotMerged { .. })),
        "{unnamed:?}"
    );
    assert_eq!(
        l.deps.stores.verdicts.slicing_merges(PLANNING_SLUG).await?,
        [head.as_str()]
    );

    // Jann closed it meanwhile: nothing is merged, the state is recorded.
    l.gh_pr("42", &pr("CLOSED"))?;
    step(&l, merge).await?;
    let stored = l
        .deps
        .stores
        .runs
        .pr_for(PLANNING_SLUG, 42)
        .await?
        .ok_or("no pr")?;
    assert_eq!(stored.state, PrState::Closed);
    assert_eq!(
        l.gh_calls_of("pr merge")?.len(),
        1,
        "only the first try merged"
    );
    l.finish().await
}

// The clone is the worker's, so its configuration is the worker's too: a hook, a `pushurl`, an
// `insteadOf` rewrite, alternates or an alternate refs command in it must neither see Loom's token
// nor redirect or feed the push. The push goes from Loom's inspection repository, so nothing of
// the clone is read at all (decision 0058); the clone is kept here (`keep_run_dirs`) only so the
// worker's traps are still there when Loom finishes.
#[tokio::test]
async fn a_push_reads_nothing_of_the_clone() -> Res<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut l = Loop::keeping_run_dirs().await?;
    l.queued().await?;
    step(&l, start(l.story(), Role::Refiner, 1)).await?;
    let run = l.last_run(&l.story()).await?;
    let work = l.run_dir(run).join("work");
    assert!(work.join(".git").is_dir(), "the clone is kept for the test");
    let component = l.rig.world.component.clone();
    // A decoy the worker would like the push (and the token) to go to.
    let decoy = l.rig.world.file("decoy.git");
    fs::create_dir_all(&decoy)?;
    git(&decoy, &["init", "-q", "--bare"])?;
    let marker = l.rig.world.file("hook-ran.txt");
    let hook = work.join(".git/hooks/pre-push");
    fs::write(
        &hook,
        format!("#!/bin/sh\nenv > '{}'\nexit 0\n", marker.display()),
    )?;
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755))?;
    let url = component.display().to_string();
    let decoy_url = decoy.display().to_string();
    let alternate = l.rig.world.file("alternate-ran.txt");
    let elsewhere = l.rig.world.file("elsewhere");
    fs::create_dir_all(&elsewhere)?;
    fs::write(
        work.join(".git/objects/info/alternates"),
        format!("{}\n", elsewhere.display()),
    )?;
    let hooks = work.join(".git/hooks").display().to_string();
    let touch = format!("touch '{}'", alternate.display());
    for (key, value) in [
        (format!("url.{decoy_url}.insteadOf"), url.as_str()),
        ("remote.origin.pushurl".to_owned(), decoy_url.as_str()),
        ("core.hooksPath".to_owned(), hooks.as_str()),
        ("core.alternateRefsCommand".to_owned(), touch.as_str()),
    ] {
        git(&work, &["config", &key, value])?;
    }
    l.deps.component_remote =
        Remote::with_token_var("T").with_env_source(|_| Some("s3cr3t-token".into()));

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    assert!(
        !marker.exists(),
        "the clone's hook ran: {:?}",
        fs::read_to_string(&marker)
    );
    assert!(!alternate.exists(), "the clone's command ran");
    assert!(has_branch(&component, "story/SH-2"));
    assert!(!has_branch(&decoy, "story/SH-2"), "the push was redirected");
    assert_eq!(l.state(&l.story()).await?, "refined");
    l.finish().await
}

// `ls-remote` matches a name by its last parts, so a branch `a/refs/heads/<branch>` is listed with
// `<branch>`, and before it: only the exact ref is the branch.
// AC: TU-05.1
#[tokio::test]
async fn the_tip_of_a_branch_is_not_that_of_one_whose_name_ends_like_it() -> Res<()> {
    let l = Loop::new().await?;
    refined(&l).await?;
    let component = l.rig.world.component.clone();
    let url = component.display().to_string();
    let (main, story) = (tip(&component, MAIN), tip(&component, "story/SH-2"));
    assert_ne!(main, story);
    let decoy = "refs/heads/a/refs/heads/story/SH-2";
    git(&component, &["update-ref", decoy, &main])?;
    let other = "refs/heads/a/refs/heads/story/SH-9";
    git(&component, &["update-ref", other, &main])?;

    let remote = &l.deps.component_remote;

    assert_eq!(remote.tip(&url, "story/SH-2").await?, Some(story));
    assert_eq!(remote.tip(&url, "story/SH-9").await?, None);
    l.finish().await
}
