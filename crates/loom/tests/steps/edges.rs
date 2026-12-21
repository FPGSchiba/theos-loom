//! The edges of the steps: what a restart, a refusing remote, a moved branch or a missing record does.
//! Part of the `steps` test binary (included from `steps.rs`, which holds the helpers).

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use loom::step::{ComponentRepo, ComponentRepos, PlanningRepos, Remote, RoleCaps, StepError};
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
    let repos = PlanningRepos::new(clone.clone());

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
    let unreadable = PlanningRepos::new(clone.join("missing")).find("web").await;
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
fn refuse_pushes(remote: &Path) -> Res<()> {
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
    let (run, _) = sliced(&l).await?;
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
    let (run, _) = sliced(&l).await?;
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
    // It is pushed after Loom read the branch's tip and before Loom pushes the deletion.
    let calls = Arc::new(AtomicUsize::new(0));
    let (count, racer) = (Arc::clone(&calls), other.clone());
    l.deps.planning_remote = Remote::with_token_var("T").with_env_source(move |_| {
        if count.fetch_add(1, Ordering::SeqCst) == 2 {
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
    l.finish().await
}

#[tokio::test]
async fn a_slicer_whose_clone_is_lost_blocks_the_epic() -> Res<()> {
    let l = Loop::new().await?;
    let (run, _) = sliced(&l).await?;
    l.rig.driver.discard(run);

    finished(&l, run).await?;

    assert_eq!(l.state(&l.epic()).await?, "blocked");
    l.finish().await
}

#[tokio::test]
async fn an_escalated_refiner_whose_clone_is_lost_only_warns() -> Res<()> {
    let l = Loop::with(Arc::new(Custom {
        escalate: true,
        ..Custom::default()
    }))
    .await?;
    l.queued().await?;
    step(&l, start(l.story(), Role::Refiner, 1)).await?;
    let run = l.last_run(&l.story()).await?;
    l.rig.driver.discard(run);

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    assert_eq!(l.state(&l.story()).await?, "refining");
    assert!(!has_branch(&l.rig.world.component, "story/SH-2"));
    l.finish().await
}

#[tokio::test]
async fn the_loom_section_says_when_there_were_no_decisions_and_no_clone_to_read() -> Res<()> {
    let l = Loop::new().await?;
    l.rig.script(&json!({"skip": ["question"]}))?;
    refined(&l).await?;
    l.rig.script(&json!({}))?;
    let run = implemented(&l).await?;
    l.rig.driver.discard(run);

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    let edits = l.gh_calls_of("pr edit")?;
    let body = edits[0].last().ok_or("no body")?;
    assert!(
        body.contains("- Subagent dispatches: not available"),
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
    let scratch = l.rig.world.file("scratch-by-id");
    fs::create_dir_all(&scratch)?;

    Remote::ambient()
        .fetch_into(&scratch, &url, "main", &wanted)
        .await?;

    assert_eq!(git(&scratch, &["cat-file", "-t", &wanted])?, "commit");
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

#[tokio::test]
async fn the_loom_section_counts_the_dispatches_that_were_denied() -> Res<()> {
    let l = Loop::new().await?;
    refined(&l).await?;
    let run = implemented(&l).await?;
    let work = l.rig.driver.work_dir(run);
    let denied = loom_run::dispatch::Entry::now(
        Role::Implementer,
        loom_run::dispatch::Template::TaskReviewer,
        false,
    )?;
    loom_run::dispatch::append(&work, &denied)?;

    step(
        &l,
        Step::Finish {
            item: l.story(),
            run,
        },
    )
    .await?;

    let edits = l.gh_calls_of("pr edit")?;
    let body = edits[0].last().ok_or("no body")?;
    assert!(body.contains("task-reviewer 1 allowed, 1 denied"), "{body}");
    l.finish().await
}
