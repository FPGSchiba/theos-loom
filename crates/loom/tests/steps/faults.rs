//! Whose fault a failed step is (spec P05 §11.2): `loom::step::fault` on the loop's world, whose
//! repositories are real and whose `gh` is the fake one. Part of the `steps` test binary (included from
//! `steps.rs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use loom::driver::DriverError;
use loom::github::GithubError;
use loom::inspect::InspectError;
use loom::poll::{PlanningError, PollError};
use loom::step::{Remote, StepDeps, StepError, fault};
use loom_core::decider::DeciderError;
use loom_core::fault::{Fault, Place};
use loom_core::kit::Role;
use loom_core::reconcile::Step;
use loom_core::run::RunId;
use loom_core::state::ItemRef;
use loom_plan::ReadError;
use loom_run::git::GitError;
use loom_run::runner::RunError;
use loom_store::StoreError;

use crate::Custom;
use crate::loop_world::{COMPONENT_SLUG, Loop, PLANNING_SLUG};
use crate::reconciler::new_run;
use crate::world::{Res, STORY};

/// The place of the repository `repo`.
pub fn repository(repo: &str) -> Place {
    Place::Repository { repo: repo.into() }
}

/// The place that is `item` itself.
pub fn own(item: &ItemRef) -> Place {
    Place::Item {
        kind: item.kind,
        key: item.key.clone(),
    }
}

/// Moves a repository out of reach; returns where it is now.
pub fn moved(path: &Path) -> Res<PathBuf> {
    let gone = path.with_extension("gone");
    fs::rename(path, &gone)?;
    Ok(gone)
}

/// A finish of the story, whose run is recorded, and a merge of the epic's slicing.
async fn two_steps(l: &Loop) -> Res<(Step, Step)> {
    l.queued().await?;
    let mut run = new_run(&l.story(), Role::Refiner, 1);
    run.inputs.repo.url = l.rig.world.component.display().to_string();
    l.deps.stores.runs.start(&run).await?;
    let finish = Step::Finish {
        item: l.story(),
        run: run.id,
    };
    let merge = Step::MergeSlicing {
        epic: l.epic(),
        pr: 1,
    };
    Ok((finish, merge))
}

/// Asserts the place of each error.
async fn told(l: &Loop, rows: Vec<(StepError, &Step, Option<Place>)>) {
    for (error, step, place) in rows {
        let found = fault::of(&error, step, &l.deps).await;
        assert_eq!(found.map(|f| f.place), place, "{error:?}");
    }
}

fn disk() -> std::io::Error {
    std::io::Error::other("disk")
}

fn no_git() -> GitError {
    GitError::Spawn {
        command: "git".into(),
        source: disk(),
    }
}

// Each row's place by spec §11.2; the database has none.
// AC: TU-05.4
#[tokio::test]
async fn an_error_of_a_step_is_told_at_the_place_its_type_names() -> Res<()> {
    let l = Loop::new().await?;
    let (finish, merge) = two_steps(&l).await?;
    let away = || StoreError::Database(sqlx::Error::PoolClosed);
    let var = || String::from("T");
    let no_gh = GithubError::Spawn {
        command: "gh pr view".into(),
        source: disk(),
    };
    let no_url = StepError::Component {
        component: "web".into(),
        reason: "no URL".into(),
    };
    let web = Place::Component {
        component: "web".into(),
    };
    let kit = || repository("shop/kit");
    let host = || Some(Place::Host);
    let no_disk = Fault::new(Place::Host, "no space left");
    let no_podman = Fault::new(Place::Host, "no podman");
    let no_kit = Fault::new(kit(), "no such version");
    told(
        &l,
        vec![
            (away().into(), &finish, None),
            (DriverError::from(away()).into(), &finish, None),
            (not_recorded(away()), &finish, None),
            (DriverError::Cancelled.into(), &finish, None),
            (StepError::MissingToken { var: var() }, &finish, host()),
            (
                StepError::Io {
                    what: "read",
                    source: disk(),
                },
                &finish,
                host(),
            ),
            (
                GithubError::MissingToken { var: var() }.into(),
                &finish,
                host(),
            ),
            (no_gh.into(), &finish, host()),
            (no_git().into(), &finish, host()),
            (
                DriverError::Start(RunError::NoRuntime).into(),
                &finish,
                host(),
            ),
            (
                GitError::WorkerClone {
                    command: "git log".into(),
                    path: "w".into(),
                }
                .into(),
                &finish,
                host(),
            ),
            (PlanningError::NotWhole.into(), &finish, host()),
            (
                PlanningError::Read(ReadError::NoLoomToml("p".into())).into(),
                &finish,
                host(),
            ),
            (DriverError::Prepare(no_disk).into(), &finish, host()),
            (PollError::Git(no_git()).into(), &merge, host()),
            (DriverError::Settle(no_podman).into(), &finish, host()),
            (
                DeciderError::Unavailable("away".into()).into(),
                &merge,
                Some(Place::Decider),
            ),
            (no_url, &finish, Some(web.clone())),
            (StepError::BadUrl("-x".into()), &finish, Some(web)),
            (
                StepError::BadUrl("-x".into()),
                &merge,
                Some(repository(PLANNING_SLUG)),
            ),
            // The kit is the same one for every item, whether its repository answers or not.
            (DriverError::Prepare(no_kit).into(), &finish, Some(kit())),
        ],
    )
    .await;
    l.finish().await
}

/// A store that failed, or refused, while a run was prepared.
fn not_recorded(source: StoreError) -> StepError {
    let what = "the run was not allowed to start";
    let source = Arc::new(source);
    DriverError::Record { what, source }.into()
}

/// An export that ran into its time limit.
fn slow_tree() -> StepError {
    InspectError::OutOfTime("slow".into()).into()
}

// The repositories of the loop answer, and so does the decider: what fails there was refused.
// AC: TU-05.4
#[tokio::test]
async fn what_a_place_that_works_refuses_is_the_item_s() -> Res<()> {
    let l = Loop::new().await?;
    let (finish, merge) = two_steps(&l).await?;
    let story = || Some(own(&l.story()));
    let epic = || Some(own(&l.epic()));
    let gh = || String::from("gh pr view");
    let limit = Duration::from_secs(1);
    let slow = || GitError::TimedOut {
        command: "git fetch".into(),
        limit,
    };
    let refused = Fault::new(repository(PLANNING_SLUG), "refused");
    let unknown = || StoreError::NoSuchRun { run: RunId::new() };
    // No run of it is recorded, so nobody can tell which repository it is about.
    let lost = Step::Finish {
        item: l.story(),
        run: RunId::new(),
    };
    let unreadable = GithubError::Unreadable {
        command: gh(),
        reason: "no JSON".into(),
    };
    let no_record = StepError::Run {
        run: RunId::new(),
        reason: "no record".into(),
    };
    let no_pr = StepError::NoPullRequest {
        key: STORY.into(),
        branch: "b".into(),
    };
    let not_merged = StepError::NotMerged {
        repo: "o/n".into(),
        number: 1,
    };
    let stale = StepError::StaleBranch {
        branch: "b".into(),
        detail: "stale info".into(),
    };
    told(
        &l,
        vec![
            (
                GithubError::TimedOut {
                    command: gh(),
                    limit,
                }
                .into(),
                &merge,
                epic(),
            ),
            (unreadable.into(), &merge, epic()),
            (slow().into(), &finish, story()),
            (PollError::Git(slow()).into(), &merge, epic()),
            (InspectError::Git(slow()).into(), &finish, story()),
            (InspectError::Refused("no".into()).into(), &merge, epic()),
            (InspectError::Refused("no".into()).into(), &lost, story()),
            // The tree is the worker's, and its merge's.
            (slow_tree(), &finish, story()),
            (slow_tree(), &merge, epic()),
            // The store answered: it refused this item's move, or does not know its run.
            (unknown().into(), &finish, story()),
            (DriverError::from(unknown()).into(), &finish, story()),
            (not_recorded(unknown()), &merge, epic()),
            (DriverError::Settle(refused).into(), &merge, epic()),
            (DeciderError::Failed("no".into()).into(), &merge, epic()),
            (StepError::Plan("no branch".into()), &merge, epic()),
            (StepError::ItemGone { key: STORY.into() }, &finish, story()),
            (no_record, &finish, story()),
            (no_pr, &finish, story()),
            (not_merged, &merge, epic()),
            (stale, &finish, story()),
        ],
    )
    .await;
    l.finish().await
}

/// What `gh pr view` says while GitHub does not take the call.
fn gh_failed() -> StepError {
    GithubError::Failed {
        command: "gh pr view".into(),
        status: "exit 1".into(),
        stderr: "HTTP 502".into(),
    }
    .into()
}

// The same failure, told apart by asking the repository once more.
// AC: TU-05.4
#[tokio::test]
async fn a_repository_that_answers_leaves_the_fault_with_the_item_and_one_that_is_away_has_it()
-> Res<()> {
    let l = Loop::new().await?;
    let merge = Step::MergeSlicing {
        epic: l.epic(),
        pr: 1,
    };
    let place =
        async |deps: &StepDeps| fault::of(&gh_failed(), &merge, deps).await.map(|f| f.place);
    assert_eq!(place(&l.deps).await, Some(own(&l.epic())));

    l.github_is_away(true)?;
    assert_eq!(place(&l.deps).await, Some(repository(PLANNING_SLUG)));
    // A story whose repository nobody can tell waits alone.
    let unknown = Step::Finish {
        item: l.story(),
        run: RunId::new(),
    };
    let alone = fault::of(&gh_failed(), &unknown, &l.deps).await;
    assert_eq!(alone.map(|f| f.place), Some(own(&l.story())));
    l.github_is_away(false)?;

    // Git is away, and GitHub's API is not.
    let gone = moved(&l.rig.world.planning_remote)?;
    assert_eq!(place(&l.deps).await, Some(repository(PLANNING_SLUG)));
    fs::rename(gone, &l.rig.world.planning_remote)?;

    // Both answer, and another step is busy in Loom's own inspection repository of it.
    let inspection = l.deps.driver.inspection(PLANNING_SLUG).await?;
    let busy = inspection.lock().await;
    assert_eq!(place(&l.deps).await, Some(own(&l.epic())));
    drop(busy);

    // Or that is broken.
    fs::write(inspection.path().join("config"), "[core]\n\tbare = no\n")?;
    assert_eq!(place(&l.deps).await, Some(repository(PLANNING_SLUG)));
    l.finish().await
}

// The question comes after a failure that may have waited long already.
// AC: TU-05.4
#[tokio::test]
async fn the_question_whether_a_repository_answers_has_a_time_limit_of_its_own() -> Res<()> {
    let l = Loop::new().await?;
    assert!(l.deps.gh.reachable(COMPONENT_SLUG).await);
    let calls = l.gh_calls_of("api")?;
    assert_eq!(calls, [["api", "repos/shop/web", "--silent"]]);
    // The call itself may take two minutes, and the fake waits for ten.
    let (moment, soon) = (Duration::from_millis(300), Duration::from_mins(1));
    let hangs = l.deps.gh.clone().with_env("FAKE_GH_HANG", "1");
    let hangs = hangs.with_question_limit(moment);
    let answer = tokio::time::timeout(soon, hangs.reachable(COMPONENT_SLUG)).await;
    assert!(!answer?);

    let (remote, url) = (
        Remote::ambient(),
        l.rig.world.component.display().to_string(),
    );
    assert!(remote.reachable(&url).await);
    // A git host that takes the connection and never says a word.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let at = format!("http://{}/shop/web.git", silent.local_addr()?);
    let impatient = remote.clone().with_question_limit(moment);
    let answer = tokio::time::timeout(soon, impatient.reachable(&at)).await;
    assert!(!answer?);
    let reached = tokio::time::timeout(soon, silent.accept()).await?;
    assert!(reached.is_ok(), "git never asked it");
    for bad in ["/nowhere.git", "--upload-pack=x", ""] {
        assert!(!remote.reachable(bad).await, "{bad}");
    }
    l.finish().await
}

// The call failed, and the decider does not say that it is there either: it is away for everybody.
// AC: TU-05.4
#[tokio::test]
async fn a_decider_that_fails_and_does_not_answer_is_held_itself() -> Res<()> {
    let decider = Arc::new(Custom::default());
    let l = Loop::with(decider.clone()).await?;
    let merge = Step::MergeSlicing {
        epic: l.epic(),
        pr: 1,
    };
    let failed = || StepError::from(DeciderError::Failed("out of ideas".into()));
    told(&l, vec![(failed(), &merge, Some(own(&l.epic())))]).await;

    decider.away.store(true, Ordering::SeqCst);
    told(&l, vec![(failed(), &merge, Some(Place::Decider))]).await;
    l.finish().await
}

// GitHub is away: each step's fault is at the repository that the step works in, and a step that works in
// none, or in one that nobody can tell, waits alone.
// AC: TU-05.4
#[tokio::test]
async fn a_step_s_failure_is_told_at_the_repository_it_works_in() -> Res<()> {
    let l = Loop::new().await?;
    let (finish, merge) = two_steps(&l).await?;
    let (epic, story) = (l.epic(), l.story());
    let run = l.last_run(&story).await?;
    l.deps
        .stores
        .runs
        .pr(COMPONENT_SLUG, 7, &story, run)
        .await?;
    let start = |item: &ItemRef, role| Step::StartRun {
        item: item.clone(),
        role,
        attempt: 1,
    };
    let poll = |pr| Step::PollPr {
        item: story.clone(),
        pr,
    };
    let retry = Step::Retry {
        item: story.clone(),
        role: Role::Refiner,
        failed: run,
    };
    let block = Step::Block {
        item: story.clone(),
        runs: Vec::new(),
        note: "n".into(),
    };
    let intake = Step::IntakeEpic { epic: epic.clone() };
    let review = Step::ReviewSlicing { epic, pr: 1 };
    l.github_is_away(true)?;
    let planning = || Some(repository(PLANNING_SLUG));
    let component = || Some(repository(COMPONENT_SLUG));
    let alone = || Some(own(&l.story()));
    let rows = [
        (&intake, planning()),
        (&review, planning()),
        (&merge, planning()),
        (&start(&l.epic(), Role::Slicer), planning()),
        (&start(&story, Role::Refiner), component()),
        (&retry, component()),
        (&finish, component()),
        (&poll(7), component()),
        (&poll(8), alone()),
        (&block, alone()),
    ];
    for (step, place) in rows {
        let found = fault::of(&gh_failed(), step, &l.deps).await;
        assert_eq!(found.map(|f| f.place), place, "{step:?}");
    }
    l.finish().await
}

// The kit's URL is the configuration's: no run can start, and the message does not repeat the URL.
// AC: TU-05.4
#[tokio::test]
async fn a_kit_without_a_repository_name_is_the_host_s_fault() -> Res<()> {
    let mut l = Loop::new().await?;
    l.queued().await?;
    l.deps.settings.kit.repository = "secret".into();
    let start = Step::StartRun {
        item: l.story(),
        role: Role::Refiner,
        attempt: 1,
    };

    let failed = loom::step::execute(&l.deps, &start).await;

    let error = failed.err().ok_or("it started")?;
    let found = fault::of(&error, &start, &l.deps).await.ok_or("no fault")?;
    assert_eq!(found.place, Place::Host);
    assert!(!found.what.contains("secret"), "{}", found.what);
    assert_eq!(l.runs(&l.story()).await?.len(), 0);
    l.finish().await
}
