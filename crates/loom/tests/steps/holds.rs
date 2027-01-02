//! Loom's faults become holds (spec P05 §11.2, §11.3, §11.7): what breaks on Loom's side costs time,
//! never a retry or a blocked item, and no paid run is repeated without a wait. Part of the `steps` test
//! binary (included from `steps.rs`).
//!
//! Every test drives the reconciler pass by pass. The holds wait as in production, and the tests let the
//! gaps pass themselves.

use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use loom::reconciler::{PollSource, Reconciler, no_sweep};
use loom::step::StepDeps;
use loom_core::decider::Decider;
use loom_core::fault::{Fault, Place};
use loom_core::kit::Role;
use loom_core::reconcile::Step;
use loom_core::reconcile::holds::{Hold, StepKind};
use loom_core::run::StopCause;
use loom_core::state::{Cause, EpicState, ItemRef, StoryState, Target};
use loom_store::holds::NextTry;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::Custom;
use crate::edges::refuse_pushes;
use crate::faults::{moved, own, repository};
use crate::loop_world::Loop;
use crate::reconciler::{Gate, config, eventually, new_run, reconciler};
use crate::sandbox::{
    self, BACKLOG, BACKLOG_FILE, BARE_EPIC, EPIC, REVIEW, STORY, Sandbox, WITH_STORY,
    WITHOUT_STORIES, commit_as_jann,
};
use crate::world::{MAIN, Res};

/// How long a test waits for what comes at once unless something is broken.
pub const PATIENCE: Duration = Duration::from_mins(2);

/// Everything but the epic with a story.
pub const ONLY_THE_STORY: [&str; 3] = [WITHOUT_STORIES, BACKLOG_FILE, REVIEW];
/// Everything but the epic without stories.
pub const ONLY_THE_BARE_EPIC: [&str; 3] = [WITH_STORY, BACKLOG_FILE, REVIEW];
/// Everything but the backlog story.
pub const ONLY_THE_BACKLOG_STORY: [&str; 2] = ["components/sandbox/initiative-sandbox", REVIEW];

pub fn story() -> ItemRef {
    Sandbox::story(STORY, Some(EPIC))
}

/// The text of a ready backlog story.
fn backlog_story(key: &str) -> String {
    format!(
        "---\ntype: story\ntitle: \"Story {key}\"\nkey: {key}\nloom: ready\n---\n\n# Story {key}\n\n\
         ## Requirements\n\n1. **It greets**\n   **Given** a person called Ada\n   **When** the crate \
         greets her\n   **Then** the greeting is \"Hello, Ada!\"\n"
    )
}

/// Adds the ready backlog stories `keys` to the component `component`.
pub fn add_stories(sb: &Sandbox, component: &str, keys: &[&str]) -> Res<()> {
    let files: Vec<(String, String)> = keys
        .iter()
        .map(|key| {
            let path = format!("components/{component}/backlog/story-{key}.md");
            (path, backlog_story(key))
        })
        .collect();
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(p, t)| (p.as_str(), t.as_str()))
        .collect();
    commit_as_jann(&sb.l.rig.world.planning_remote, MAIN, &files)?;
    Ok(())
}

/// The only hold there is.
pub async fn only_hold(l: &Loop) -> Res<Hold> {
    let mut holds = l.holds().await?;
    if holds.len() != 1 {
        return Err(format!("not one hold: {holds:?}").into());
    }
    Ok(holds.remove(0))
}

/// Drives until something is held.
pub async fn until_held(sb: &Sandbox) -> Res<Hold> {
    sb.drive_until("a hold", async |s| Ok(!s.l.holds().await?.is_empty()))
        .await?;
    only_hold(&sb.l).await
}

pub async fn until_state(sb: &Sandbox, item: &ItemRef, state: &str) -> Res<()> {
    sb.drive_until(&format!("{} {state}", item.key), async |s| {
        Ok(s.l.state(item).await? == state)
    })
    .await
}

/// Every run there is, of any item, oldest first: its item, role and attempt.
pub async fn all_runs(l: &Loop) -> Res<Vec<(String, String, i32)>> {
    let all = sqlx::query_as("select key, role, attempt from runs order by started_at, id");
    Ok(all.fetch_all(l.rig.db.pool()).await?)
}

/// The CLI's own lines when it cannot sign in, before the model said a word.
pub fn no_sign_in() -> Value {
    json!({"first_lines": [
        {"type": "system", "subtype": "api_retry", "attempt": 1, "error_status": 401,
         "error": "authentication_failed"}
    ]})
}

/// The CLI's lines when the plan's limit is reached, after the work.
pub fn limited(resets_at: Option<i64>) -> Value {
    json!({"last_lines": [{"type": "rate_limit_event", "rate_limit_info": {
        "status": "rejected", "rateLimitType": "five_hour", "resetsAt": resets_at
    }}]})
}

// AC: TU-05.6, TU-05.4
#[tokio::test]
async fn a_merge_that_github_refuses_three_times_waits_and_never_blocks_the_epic() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BARE_EPIC).await?.with_gaps(1);
    let epic = Sandbox::epic(BARE_EPIC, "sandbox");
    sb.l.refuse_merges(3)?;
    let mut hold = until_held(&sb).await?;
    for tries in 1..=3 {
        if tries > 1 {
            sb.l.gaps_pass().await?;
            sb.drive(1).await?;
            hold = only_hold(&sb.l).await?;
        }
        assert_eq!((&hold.place, hold.kind), (&own(&epic), StepKind::SlicingPr));
        assert!(hold.what.contains("required check missing"), "{hold:?}");
        assert_eq!(hold.tries, tries);
        // Its next try is not due, so nothing is asked of GitHub meanwhile.
        sb.drive(2).await?;
        let asked = sb.l.gh_calls_of("pr merge")?.len();
        assert_eq!(asked, usize::try_from(tries)?);
        assert_eq!(sb.l.state(&epic).await?, "slicing");
    }

    sb.l.gaps_pass().await?;
    until_state(&sb, &epic, "active").await?;

    let history = sb.l.hold_history().await?;
    let slicing = (
        "item epic SB-3".to_owned(),
        "slicing-pr".to_owned(),
        3,
        true,
    );
    assert_eq!(history, [slicing]);
    assert_eq!(
        all_runs(&sb.l).await?[..1],
        [("SB-3".into(), "slicer".into(), 1)]
    );
    sb.finish().await
}

// The cause stays for three tries: the story waits, visibly, and its run is not repeated.
// AC: TU-05.4
#[tokio::test]
async fn a_finish_whose_push_is_refused_waits_with_the_cause_and_never_blocks_its_item() -> Res<()>
{
    let sb = Sandbox::new(&ONLY_THE_STORY).await?.with_gaps(1);
    refuse_pushes(&sb.component)?;
    let first = until_held(&sb).await?;
    assert_eq!((first.place, first.kind), (own(&story()), StepKind::Finish));
    assert!(first.what.contains("refused"), "{}", first.what);
    for _ in 0..2 {
        sb.l.gaps_pass().await?;
        sb.drive(2).await?;
    }
    let hold = only_hold(&sb.l).await?;
    assert_eq!((hold.tries, hold.since), (3, first.since));
    assert_eq!(sb.l.state(&story()).await?, "refining");

    fs::remove_file(sb.component.join("hooks/pre-receive"))?;
    sb.l.gaps_pass().await?;
    until_state(&sb, &story(), "refined").await?;

    assert_eq!(
        all_runs(&sb.l).await?,
        [("SB-2".into(), "refiner".into(), 1)]
    );
    assert_eq!(sb.l.holds().await?, []);
    sb.finish().await
}

// The repository is away: it holds back every step that uses it, and the next story starts no run there.
// AC: TU-05.4
#[tokio::test]
async fn a_repository_that_is_away_holds_back_every_step_that_uses_it() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?.with_gaps(1);
    sb.drive_until("the refiner judged", async |s| {
        let runs = s.l.runs(&story()).await?;
        Ok(runs.iter().any(|r| r.verdict.is_some()))
    })
    .await?;
    add_stories(&sb, "sandbox", &["SB-7"])?;
    let gone = moved(&sb.component)?;

    sb.drive(3).await?;

    let hold = only_hold(&sb.l).await?;
    let place = repository(sandbox::COMPONENT_SLUG);
    assert_eq!(
        (hold.place, hold.kind, hold.tries),
        (place, StepKind::Finish, 1)
    );
    assert_eq!(hold.holds_back, ["SB-2", "SB-7"]);
    assert_eq!(all_runs(&sb.l).await?.len(), 1);

    fs::rename(gone, &sb.component)?;
    sb.l.gaps_pass().await?;
    until_state(&sb, &story(), "refined").await?;
    assert_eq!(sb.l.holds().await?, []);
    sb.finish().await
}

// One badly configured component does not take the only slot.
// AC: TU-05.1
#[tokio::test]
async fn a_component_with_a_bad_url_leaves_the_slot_to_the_next_component() -> Res<()> {
    let without = [
        WITHOUT_STORIES,
        BACKLOG_FILE,
        "components/sandbox-review/initiative-review",
    ];
    let sb = Sandbox::new(&without).await?.with_gaps(1);
    sb.jann_edits("components/sandbox/component.toml", |text| {
        let url = format!("repo = \"{}\"", sb.component.display());
        text.replace(&url, "repo = \"nowhere\"")
    })?;
    add_stories(&sb, "sandbox-review", &["SR-5"])?;
    let second = ItemRef {
        component: "sandbox-review".into(),
        ..Sandbox::story("SR-5", None)
    };

    until_state(&sb, &second, "in-review").await?;

    let hold = only_hold(&sb.l).await?;
    let component = Place::Component {
        component: "sandbox".into(),
    };
    assert_eq!(
        (hold.place, hold.kind, hold.tries),
        (component, StepKind::Start, 1)
    );
    assert_eq!(hold.holds_back, ["SB-2"]);
    assert!(
        all_runs(&sb.l)
            .await?
            .iter()
            .all(|(key, _, _)| key == "SR-5")
    );
    assert_eq!(sb.l.state(&story()).await?, "queued");
    sb.finish().await
}

// The worker image is missing: one try a gap for all of them, and no retry is used for it.
// AC: TU-05.4
#[tokio::test]
async fn a_launcher_that_is_down_costs_one_start_a_try_and_no_story_its_attempt() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BACKLOG_STORY).await?.with_gaps(1);
    add_stories(&sb, "sandbox", &["SB-7", "SB-8"])?;
    let keys = [BACKLOG, "SB-7", "SB-8"];
    sb.l.launcher_is_down(true)?;
    let mut hold = until_held(&sb).await?;
    for tries in 1..=5 {
        if tries > 1 {
            sb.l.gaps_pass().await?;
            sb.drive(1).await?;
            hold = only_hold(&sb.l).await?;
        }
        assert_eq!((&hold.place, hold.kind), (&Place::Host, StepKind::Start));
        assert!(hold.what.contains("no such image"), "{hold:?}");
        assert_eq!(hold.tries, tries);
        sb.drive(2).await?;
        assert_eq!(all_runs(&sb.l).await?.len(), usize::try_from(tries)?);
    }
    assert_eq!(only_hold(&sb.l).await?.holds_back, keys);

    sb.l.launcher_is_down(false)?;
    sb.l.gaps_pass().await?;
    sb.drive_until("every story refined", async |s| {
        for key in keys {
            let state = s.l.state(&Sandbox::story(key, None)).await?;
            assert_ne!(state, "blocked", "{key}");
            if ["none", "queued", "refining"].contains(&state.as_str()) {
                return Ok(false);
            }
        }
        Ok(true)
    })
    .await?;

    let runs = all_runs(&sb.l).await?;
    assert!(runs.iter().all(|(_, _, attempt)| *attempt == 1), "{runs:?}");
    assert_eq!(sb.l.holds().await?, []);
    sb.finish().await
}

/// Makes the database refuse `what` for the first `n` times: `table`, and the condition on the row.
pub async fn refuse(l: &Loop, n: u32, table: &str, on: &str) -> Res<()> {
    for sql in [
        // A sequence counts on when the write it refuses is rolled back.
        "create sequence refusals".to_owned(),
        format!(
            "create function refuse() returns trigger language plpgsql as $$ begin \
             if nextval('refusals') <= {n} then raise exception 'the database is away'; end if; \
             return new; end $$"
        ),
        format!(
            "create trigger refuse before {on} on {table} for each row execute function refuse()"
        ),
    ] {
        sqlx::query(&sql).execute(l.rig.db.pool()).await?;
    }
    Ok(())
}

// AC: TU-05.4
#[tokio::test]
async fn an_end_that_the_database_refuses_twice_is_stored_and_the_next_story_starts() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BACKLOG_STORY).await?.with_gaps(1);
    add_stories(&sb, "sandbox", &["SB-7"])?;
    refuse(&sb.l, 2, "runs", "update of ended_at").await?;

    sb.drive_until("the second story's run", async |s| {
        Ok(all_runs(&s.l)
            .await?
            .iter()
            .any(|(key, _, _)| key == "SB-7"))
    })
    .await?;

    let (asked,): (i64,) = sqlx::query_as("select last_value from refusals")
        .fetch_one(sb.l.rig.db.pool())
        .await?;
    assert!(asked > 2, "the first two were refused: {asked}");
    // The run goes on like any other: it is settled and finished.
    sb.drive_until("the first run closed", async |s| {
        let runs = s.l.runs(&Sandbox::story(BACKLOG, None)).await?;
        Ok(runs[0].closed_at.is_some())
    })
    .await?;
    let run = &sb.l.runs(&Sandbox::story(BACKLOG, None)).await?[0];
    assert_eq!(run.stop_cause, Some(StopCause::Completed));
    assert!(run.interrupted_at.is_none());
    assert!(run.captured_at.is_some() && run.verdict.is_some());
    assert_eq!(sb.l.deps.driver.running().len(), 0);
    assert_eq!(sb.l.hold_history().await?, [], "the database has no place");
    sb.finish().await
}

// A run's hold is written before its end. A database that goes away between the two leaves a hold too
// many at worst; here it takes neither at first, and the run stays this process's until it does.
// AC: TU-05.4
#[tokio::test]
async fn a_run_s_hold_that_the_database_refuses_is_written_before_the_run_s_end() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BACKLOG_STORY).await?.with_gaps(1);
    sb.l.rig.script(&limited(Some(4_000_000_000)))?;
    refuse(&sb.l, 3, "holds", "insert or update").await?;

    let hold = until_held(&sb).await?;
    sb.drive(3).await?;

    assert_eq!(hold.next_try, Some(4_000_000_000));
    assert_eq!(all_runs(&sb.l).await?.len(), 1);
    let (first,): (bool,) = sqlx::query_as(
        "select (select since from holds) <= (select extract(epoch from ended_at)::bigint from runs)",
    )
    .fetch_one(sb.l.rig.db.pool())
    .await?;
    assert!(first);
    sb.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn an_open_record_nobody_works_on_is_ended_by_the_next_pass_and_takes_no_slot() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_BACKLOG_STORY).await?.with_gaps(1);
    let lost = new_run(&story(), Role::Refiner, 1);
    let runs = &sb.l.deps.stores.runs;
    runs.start(&lost).await?;

    sb.drive_until("a run of the story", async |s| {
        Ok(!s.l.runs(&Sandbox::story(BACKLOG, None)).await?.is_empty())
    })
    .await?;

    let row = runs.get(lost.id).await?.ok_or("no run")?;
    assert!(row.ended_at.is_some() && row.interrupted_at.is_some());
    assert_eq!(row.stop_cause, Some(StopCause::Cancelled));
    sb.finish().await
}

/// The Unix time of the database.
pub async fn now(l: &Loop) -> Res<i64> {
    Ok(l.hold_store().now().await?)
}

// AC: TU-05.4
#[tokio::test]
async fn a_rate_limit_holds_every_start_until_its_reset_also_over_a_restart() -> Res<()> {
    let mut sb = Sandbox::new(&ONLY_THE_BACKLOG_STORY).await?.with_gaps(1);
    add_stories(&sb, "sandbox", &["SB-7"])?;
    let reset = now(&sb.l).await? + 3600;
    sb.l.rig.script(&limited(Some(reset)))?;

    let hold = until_held(&sb).await?;

    assert_eq!((&hold.place, hold.kind), (&Place::Claude, StepKind::Start));
    assert_eq!(hold.next_try, Some(reset));
    sb.restart().await?;
    sb.drive(3).await?;
    let hold = only_hold(&sb.l).await?;
    assert_eq!((hold.next_try, hold.tries), (Some(reset), 1));
    assert_eq!(hold.holds_back, [BACKLOG, "SB-7"]);
    assert_eq!(all_runs(&sb.l).await?.len(), 1);
    sb.finish().await
}

// Its reset is not known: one poll interval, then the gaps, and the model's first message ends it.
// AC: TU-05.4
#[tokio::test]
async fn a_rate_limit_without_a_reset_is_tried_after_a_gap_and_ends_with_the_model_s_word()
-> Res<()> {
    for resets_at in [None, Some(1_000)] {
        let sb = Sandbox::new(&ONLY_THE_BACKLOG_STORY).await?.with_gaps(1);
        sb.l.rig.script(&limited(resets_at))?;
        let hold = until_held(&sb).await?;
        assert_eq!(hold.next_try, Some(hold.since + 60), "{resets_at:?}");
        sb.l.rig.script(&json!({}))?;
        sb.drive(2).await?;
        assert_eq!(all_runs(&sb.l).await?.len(), 1, "not before its gap");

        sb.l.gaps_pass().await?;
        sb.drive(1).await?;

        assert_eq!(sb.l.holds().await?, []);
        let runs = all_runs(&sb.l).await?;
        assert_eq!(runs, vec![(BACKLOG.to_owned(), "refiner".to_owned(), 1); 2]);
        sb.finish().await?;
    }
    Ok(())
}

// AC: TU-05.4
#[tokio::test]
async fn a_failed_sign_in_and_a_missing_price_wait_for_a_restart() -> Res<()> {
    let spend_cap = loom_run::caps::Caps {
        spend_usd: Some(1.0),
        ..loom_run::caps::Caps::default()
    };
    for (script, place) in [(no_sign_in(), Place::Claude), (json!({}), Place::Host)] {
        let mut sb = Sandbox::new(&ONLY_THE_BACKLOG_STORY).await?;
        if place == Place::Host {
            // The rig has no price list.
            sb.l.deps.settings.caps.refiner = spend_cap;
        }
        let mut sb = sb.with_gaps(1);
        sb.l.rig.script(&script)?;
        let hold = until_held(&sb).await?;
        assert_eq!((&hold.place, hold.next_try), (&place, None));
        sb.l.rig.script(&json!({}))?;
        sb.l.deps.settings.caps.refiner = loom_run::caps::Caps::default();
        sb.l.gaps_pass().await?;
        sb.drive(3).await?;
        assert_eq!(
            all_runs(&sb.l).await?.len(),
            1,
            "only a restart reads them anew"
        );

        sb.restart().await?;
        sb.drive(1).await?;

        assert_eq!(all_runs(&sb.l).await?.len(), 2);
        assert_eq!(sb.l.holds().await?, [], "{place}");
        sb.finish().await?;
    }
    Ok(())
}

// While the run goes on: what the worker needed to start is proven, the account is not.
// AC: TU-05.4
#[tokio::test]
async fn a_start_s_holds_end_as_soon_as_the_worker_got_past_their_places() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    l.seed(&l.epic(), &[Target::Epic(EpicState::Blocked)])
        .await?;
    l.rig.script(&json!({"hang": true}))?;
    let store = l.hold_store();
    let held = [
        Place::Host,
        Place::Claude,
        Place::Decider,
        own(&l.story()),
        Place::Component {
            component: "web".into(),
        },
    ];
    for place in held {
        let fault = Fault::new(place, "it was broken");
        store
            .fail(&fault, StepKind::Start, NextTry::At(1), 1)
            .await?;
    }
    let rec = reconciler(&l, l.deps.clone(), no_sweep());

    rec.pass(PollSource::Last).await?;

    let only_the_account = async || {
        let holds = l.holds().await?;
        Ok(holds.iter().map(|h| &h.place).eq([&Place::Claude]))
    };
    eventually("the worker to start", only_the_account).await?;
    assert_eq!(l.deps.driver.running().len(), 1, "the run goes on");
    // The try of the account's hold is still on its way, so nobody else tries and it is not over.
    let steps = rec.pass(PollSource::Last).await?;
    assert!(
        !steps.iter().any(|s| matches!(s, Step::StartRun { .. })),
        "{steps:?}"
    );
    assert!(only_the_account().await?);
    l.deps.driver.stop();
    rec.idle().await;
    assert!(only_the_account().await?, "the model never said a word");
    l.finish().await
}

// A start that began before something broke proves nothing about it.
// AC: TU-05.4
#[tokio::test]
async fn a_step_ends_only_the_holds_it_is_the_try_of() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let gate = Gate::over(Arc::clone(&l.deps.driver));
    let deps = StepDeps {
        driver: gate.clone(),
        ..l.deps.clone()
    };
    let rec = reconciler(&l, deps, no_sweep());
    rec.pass(PollSource::Last).await?;
    tokio::time::timeout(PATIENCE, gate.entered.notified()).await?;
    let fault = Fault::new(Place::Host, "the disk is full");
    let (store, now) = (l.hold_store(), now(&l).await?);
    store
        .fail(&fault, StepKind::Start, NextTry::Gap, now)
        .await?;

    gate.release.add_permits(1);
    rec.idle().await;

    assert!(l.runs(&l.story()).await?[0].ended_at.is_some());
    let hold = only_hold(&l).await?;
    assert_eq!((hold.place, hold.tries), (Place::Host, 1));
    l.finish().await
}

// Another run learns the reset while the account's hold is being tried: what the try finds out is older.
// AC: TU-05.4
#[tokio::test]
async fn a_hold_that_was_made_to_wait_longer_outlasts_the_try_that_was_on_its_way() -> Res<()> {
    let reset = 4_000_000_000;
    for (script, next_try) in [
        (json!({}), Some(reset)),
        (limited(None), Some(reset)),
        // It waits even longer.
        (no_sign_in(), None),
    ] {
        let l = Loop::new().await?;
        l.queued().await?;
        l.rig.script(&script)?;
        let store = l.hold_store();
        let limit = Fault::new(Place::Claude, "the limit, without its reset");
        store.fail(&limit, StepKind::Start, NextTry::Gap, 1).await?;
        let gate = Gate::over(Arc::clone(&l.deps.driver));
        let deps = StepDeps {
            driver: gate.clone(),
            ..l.deps.clone()
        };
        let rec = reconciler(&l, deps, no_sweep());
        rec.pass(PollSource::Last).await?;
        tokio::time::timeout(PATIENCE, gate.entered.notified()).await?;
        let limit = Fault::new(Place::Claude, "the limit");
        let (known, now) = (NextTry::At(reset), now(&l).await?);
        store.hold(&limit, StepKind::Start, known, now).await?;

        gate.release.add_permits(1);
        rec.idle().await;

        assert_eq!(only_hold(&l).await?.next_try, next_try, "{script}");
        l.finish().await?;
    }
    Ok(())
}

// The next try moves on before the step runs: a crash in between, or a step that never comes back, leaves
// a hold that waits.
// AC: TU-05.4
#[tokio::test]
async fn a_try_is_written_before_its_step_and_without_it_no_step_starts() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let gate = Gate::over(Arc::clone(&l.deps.driver));
    let deps = StepDeps {
        driver: gate.clone(),
        ..l.deps.clone()
    };
    let rec = reconciler(&l, deps, no_sweep());
    let fault = Fault::new(Place::Host, "the disk is full");
    let store = l.hold_store();
    store.fail(&fault, StepKind::Start, NextTry::Gap, 1).await?;
    refuse(&l, 1, "holds", "update").await?;

    let refused = rec.pass(PollSource::Last).await;
    assert!(refused.is_err(), "{refused:?}");
    rec.idle().await;
    assert_eq!(l.runs(&l.story()).await?.len(), 0);

    let steps = rec.pass(PollSource::Last).await?;
    tokio::time::timeout(PATIENCE, gate.entered.notified()).await?;
    // The step has done nothing yet.
    assert!(steps.iter().any(|s| matches!(s, Step::StartRun { .. })));
    let hold = only_hold(&l).await?;
    assert!(hold.next_try > Some(now(&l).await?), "{hold:?}");
    gate.release.add_permits(1);
    rec.idle().await;
    assert_eq!(l.holds().await?, []);
    l.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn no_run_starts_while_the_decider_is_away() -> Res<()> {
    let decider = Arc::new(Custom::default());
    decider.away.store(true, Ordering::SeqCst);
    let asked: Arc<dyn Decider> = decider.clone();
    let sb = Sandbox::deciding(&ONLY_THE_STORY, asked)
        .await?
        .with_gaps(1);

    let hold = until_held(&sb).await?;

    assert_eq!((hold.place, hold.kind), (Place::Decider, StepKind::Start));
    assert!(hold.what.contains("gone home"), "{}", hold.what);
    decider.away.store(false, Ordering::SeqCst);
    sb.drive(2).await?;
    assert_eq!(all_runs(&sb.l).await?, []);

    sb.l.gaps_pass().await?;
    until_state(&sb, &story(), "refined").await?;
    assert_eq!(sb.l.holds().await?, []);
    sb.finish().await
}

// It takes the question and never says a word: that is no reason to wait for ever.
// AC: TU-05.4
#[tokio::test]
async fn a_decider_that_never_says_whether_it_is_there_is_held() -> Res<()> {
    let decider = Arc::new(Custom::default());
    let asked: Arc<dyn Decider> = decider.clone();
    let mut sb = Sandbox::deciding(&ONLY_THE_STORY, asked).await?;
    sb.l.deps.settings.answer_limit = Duration::from_millis(200);
    let sb = sb.with_gaps(1);
    decider.silent.store(true, Ordering::SeqCst);

    let hold = tokio::time::timeout(PATIENCE, until_held(&sb)).await??;

    assert_eq!((hold.place, hold.kind), (Place::Decider, StepKind::Start));
    assert!(
        hold.what.contains("no answer within 200ms"),
        "{}",
        hold.what
    );
    assert_eq!(all_runs(&sb.l).await?, []);
    sb.finish().await
}

// One epic that the decider cannot take in does not stop the others: the decider itself answers.
// AC: TU-05.4
#[tokio::test]
async fn an_intake_the_decider_fails_on_holds_its_epic_only() -> Res<()> {
    let decider = Custom {
        chokes_on: Some(BARE_EPIC.to_owned()),
        ..Custom::default()
    };
    let sb = Sandbox::deciding(&[BACKLOG_FILE, REVIEW], Arc::new(decider))
        .await?
        .with_gaps(1);

    until_state(&sb, &story(), "refined").await?;

    let epic = Sandbox::epic(BARE_EPIC, "sandbox");
    let hold = only_hold(&sb.l).await?;
    assert_eq!((hold.place, hold.kind), (own(&epic), StepKind::Intake));
    assert_eq!(sb.l.state(&epic).await?, "intake");
    sb.finish().await
}

// AC: TU-05.1, TU-05.4
#[tokio::test]
async fn a_planning_repo_that_is_away_holds_the_polls_and_queued_stories_go_on() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?.with_gaps(1);
    until_state(&sb, &story(), "queued").await?;
    let planning = sb.l.rig.world.planning_remote.clone();
    let gone = moved(&planning)?;

    until_state(&sb, &story(), "refined").await?;

    let hold = only_hold(&sb.l).await?;
    let place = repository(sandbox::PLANNING_SLUG);
    assert_eq!(
        (hold.place, hold.kind, hold.tries),
        (place, StepKind::Poll, 1)
    );
    fs::rename(gone, &planning)?;
    add_stories(&sb, "sandbox", &["SB-7"])?;
    let knows = || {
        let last = sb.l.deps.poller.latest();
        last.is_some_and(|poll| poll.items.iter().any(|i| i.item.key == "SB-7"))
    };
    sb.rec.pass(PollSource::Fresh).await?;
    assert!(!knows(), "its next try is not due");
    sb.rec.idle().await;
    sb.l.gaps_pass().await?;
    sb.rec.pass(PollSource::Fresh).await?;
    assert!(knows());
    sb.rec.idle().await;
    assert_eq!(sb.l.holds().await?, []);
    sb.finish().await
}

// Each failed poll is one try, and a poll that Loom's host cannot make is the host's.
// AC: TU-05.4
#[tokio::test]
async fn a_poll_that_keeps_failing_waits_longer_each_time() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?.with_gaps(1);
    until_state(&sb, &story(), "queued").await?;
    let gone = moved(&sb.l.rig.world.planning_remote)?;
    for tries in 1..=2 {
        sb.l.gaps_pass().await?;
        sb.rec.pass(PollSource::Fresh).await?;
        let hold = only_hold(&sb.l).await?;
        assert_eq!((hold.kind, hold.tries), (StepKind::Poll, tries));
        sb.rec.idle().await;
    }
    fs::rename(gone, &sb.l.rig.world.planning_remote)?;
    sb.finish().await
}

// An epic's step that polls for itself meets the same planning repo.
// AC: TU-05.4
#[tokio::test]
async fn an_intake_that_cannot_poll_holds_the_intakes_of_the_planning_repo() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?.with_gaps(1);
    sb.l.deps.poller.poll().await?;
    let gone = moved(&sb.l.rig.world.planning_remote)?;

    sb.rec.pass(PollSource::Last).await?;
    sb.rec.idle().await;
    sb.rec.pass(PollSource::Last).await?;
    sb.rec.idle().await;

    let hold = only_hold(&sb.l).await?;
    let place = repository(sandbox::PLANNING_SLUG);
    assert_eq!(
        (hold.place, hold.kind, hold.tries),
        (place, StepKind::Intake, 1)
    );
    fs::rename(gone, &sb.l.rig.world.planning_remote)?;
    sb.l.gaps_pass().await?;
    until_state(&sb, &Sandbox::epic(EPIC, "sandbox"), "active").await?;
    sb.finish().await
}

/// Leaves `story` refining, with three refiners in a row that Loom ended.
pub async fn cut_off_three_runs(l: &Loop, story: &ItemRef) -> Res<()> {
    let refining = [StoryState::Queued, StoryState::Refining].map(Target::Story);
    l.seed(story, &refining).await?;
    let runs = &l.deps.stores.runs;
    for _ in 0..3 {
        let run = new_run(story, Role::Refiner, 1);
        runs.start(&run).await?;
        runs.cut_off(run.id).await?;
        runs.close(run.id).await?;
    }
    Ok(())
}

// The rest of an item whose runs Loom keeps ending is its own hold: told once, kept over a restart.
// AC: TU-05.4
#[tokio::test]
async fn an_item_s_rest_is_one_hold_that_no_pass_counts_up_and_a_restart_keeps() -> Res<()> {
    let mut sb = Sandbox::new(&ONLY_THE_BACKLOG_STORY).await?.with_gaps(1);
    let item = Sandbox::story(BACKLOG, None);
    cut_off_three_runs(&sb.l, &item).await?;

    sb.drive(3).await?;

    let hold = only_hold(&sb.l).await?;
    assert_eq!((&hold.place, hold.kind), (&own(&item), StepKind::Start));
    assert_eq!(hold.tries, 1);
    assert!(hold.what.contains("ended the last 3 runs"), "{}", hold.what);
    let ended = sb.l.runs(&item).await?[2].ended_at.ok_or("no end")?;
    assert_eq!(hold.next_try, Some(ended.unix_timestamp() + 3600));
    assert_eq!(hold.holds_back, [BACKLOG]);

    sb.restart().await?;
    sb.drive(2).await?;
    assert_eq!(only_hold(&sb.l).await?, hold);
    assert_eq!(all_runs(&sb.l).await?.len(), 3);
    sb.finish().await
}

// What a worker did is never a hold: its content blocks at once, or uses its retry.
// AC: TU-05.4
#[tokio::test]
async fn what_the_worker_s_content_causes_is_never_held() -> Res<()> {
    let sb = Sandbox::new(&ONLY_THE_STORY).await?.with_gaps(1);
    sb.l.rig
        .script(&json!({"commit_files": {"src/sneaky.rs": "fn main() {}\n"}}))?;

    until_state(&sb, &story(), "blocked").await?;

    let Cause::Blocked { note, .. } = sb.l.cause(&story()).await? else {
        return Err("not blocked".into());
    };
    assert!(note.contains("src/sneaky.rs"), "{note}");
    assert_eq!(sb.l.hold_history().await?, []);
    sb.finish().await
}

// The server stops while a step fails: the step is asked for again after the start, and nothing waits.
// AC: TU-05.4
#[tokio::test]
async fn a_step_that_fails_while_the_server_stops_writes_no_hold() -> Res<()> {
    let l = Loop::new().await?;
    l.queued().await?;
    let gate = Gate::over(Arc::clone(&l.deps.driver));
    let deps = StepDeps {
        driver: gate.clone(),
        ..l.deps.clone()
    };
    let rec = reconciler(&l, deps, no_sweep());
    let cancel = CancellationToken::new();
    let running = tokio::spawn({
        let (rec, cancel) = (Arc::clone(&rec), cancel.clone());
        async move { rec.run(cancel).await }
    });
    tokio::time::timeout(PATIENCE, gate.entered.notified()).await?;
    // The start's clone fails, as git does when Ctrl-C reaches it too.
    let gone = moved(&l.rig.world.component)?;

    cancel.cancel();
    gate.release.add_permits(10);
    running.await??;

    assert_eq!(l.hold_history().await?, []);
    fs::rename(gone, &l.rig.world.component)?;
    l.finish().await
}

// A container that does not go away costs every pass up to seven seconds: a shutdown does not wait.
// AC: TU-05.4
#[tokio::test]
async fn a_shutdown_waits_for_no_run_that_cannot_be_closed() -> Res<()> {
    let l = Loop::new().await?;
    let gate = Gate::over(Arc::clone(&l.deps.driver));
    gate.discards_hang.store(true, Ordering::SeqCst);
    let deps = StepDeps {
        driver: gate.clone(),
        ..l.deps.clone()
    };
    // The steps in progress get next to no grace, so what is left to wait for is the closing.
    let config = config(Duration::from_millis(100));
    let rec = Arc::new(Reconciler::new(deps, l.rig.db.pool(), config, no_sweep()));
    let cancel = CancellationToken::new();
    let running = tokio::spawn({
        let (rec, cancel) = (Arc::clone(&rec), cancel.clone());
        async move { rec.run(cancel).await }
    });
    // A record that nobody works on, and that nobody needs once it is ended.
    eventually("the first pass", || async {
        Ok(l.state(&l.epic()).await? != "none")
    })
    .await?;
    let over = new_run(&l.epic(), Role::Slicer, 1);
    l.deps.stores.runs.start(&over).await?;
    rec.trigger();
    tokio::time::timeout(Duration::from_secs(60), gate.discarding.notified()).await?;

    cancel.cancel();

    tokio::time::timeout(Duration::from_secs(20), running).await???;
    assert_eq!(l.deps.stores.runs.open().await?.len(), 0);
    l.finish().await
}
