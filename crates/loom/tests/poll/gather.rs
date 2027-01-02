//! `gather`: the facts of a pass from a real poll and a throwaway PostgreSQL.

use std::collections::HashSet;

use loom::facts::{GatherInput, Stores, gather};
use loom::poll::{Poll, PollConfig, Poller, clone_path};
use loom::verdict::{Check, Finding, Report};
use loom_core::component::{ComponentRef, ComponentStatus, PauseCause, RunPurpose};
use loom_core::decider::{IntakeVerdict, SlicingVerdict};
use loom_core::fault::{Fault, Place};
use loom_core::kit::{
    AskDecider, AskKind, BRIEF_FORMAT, Brief, DecidedBy, DeciderReply, Outcome, PLAN_ROOT, Role,
};
use loom_core::reconcile::holds::{Places, StepKind};
use loom_core::reconcile::{
    Facts, Mark, NotCounted, PrState, RunOutcome, SlicingMode, Step, next_steps,
};
use loom_core::run::{RunId, StopCause};
use loom_core::state::{Actor, Cause, EpicState, ItemKind, ItemRef, ItemStatus, StoryState};
use loom_store::component::{PauseChange, PauseRequest};
use loom_store::holds::{HoldStore, NextTry};
use loom_store::runs::{DeciderCall, NewRun, PrState as Stored, RunEnd, RunInputs, RunRepo};
use loom_store::state::{MoveRequest, Target};
use loom_store::testing::TestDb;
use time::{Duration, OffsetDateTime};

use crate::common::TestError;
use crate::planning::{ADD, CLEAR, EPIC, Planning, REMOVE, WISHLIST};

type TestResult = Result<(), TestError>;

const REPO: &str = "jann/planning";
const KIT: &str = "jann/kit";
/// When a rate limit resets: long after any run of these tests ended.
const RESET: i64 = 4_000_000_000;

/// The planning repo, a poller on it and a database with every store.
struct Env {
    world: Planning,
    db: TestDb,
    stores: Stores,
    holds: HoldStore,
    poller: Poller,
    started: OffsetDateTime,
}

impl Env {
    async fn new() -> Result<Env, TestError> {
        let world = Planning::new()?;
        let db = TestDb::create().await?;
        let stores = Stores::new(db.pool());
        let poller = Poller::new(PollConfig {
            project: "shop".into(),
            remote: world.remote(),
            branch: "main".into(),
            clone: clone_path(world.data()),
        });
        Ok(Env {
            world,
            holds: HoldStore::new(db.pool().clone(), std::time::Duration::from_secs(60)),
            db,
            stores,
            poller,
            started: OffsetDateTime::now_utc() - Duration::hours(1),
        })
    }

    async fn facts_of(&self, poll: &Poll, running: &HashSet<RunId>) -> Result<Facts, TestError> {
        self.gather(poll, running, 1_000).await
    }

    async fn facts_at(&self, now: i64) -> Result<Facts, TestError> {
        let poll = self.poller.poll().await?;
        self.gather(&poll, &HashSet::new(), now).await
    }

    async fn gather(
        &self,
        poll: &Poll,
        running: &HashSet<RunId>,
        now: i64,
    ) -> Result<Facts, TestError> {
        let input = GatherInput {
            poll,
            project: "shop",
            planning_repo: REPO,
            kit_repo: Some(KIT),
            holds: &self.holds,
            running_here: running,
            in_flight: &HashSet::new(),
            server_started: self.started,
            max_runs: 1,
            now,
            poll_interval: std::time::Duration::from_secs(60),
        };
        Ok(gather(&self.stores, &input).await?)
    }

    async fn facts(&self) -> Result<Facts, TestError> {
        let poll = self.poller.poll().await?;
        self.facts_of(&poll, &HashSet::new()).await
    }

    async fn finish(self) -> TestResult {
        self.db.drop_db().await?;
        Ok(())
    }

    async fn go(&self, of: &ItemRef, to: Target, once: &str) -> TestResult {
        self.stores
            .state
            .apply(&MoveRequest {
                item: of.clone(),
                to,
                actor: Actor::Loom,
                cause: Cause::Scripted { note: "t".into() },
                idempotency_key: once.into(),
            })
            .await?;
        Ok(())
    }

    /// Moves a story through `states`, one after the other.
    async fn walk(&self, of: &ItemRef, states: &[StoryState]) -> TestResult {
        for (n, state) in states.iter().enumerate() {
            let once = format!("{}-{n}-{state:?}", of.key);
            self.go(of, Target::Story(*state), &once).await?;
        }
        Ok(())
    }
}

fn epic() -> ItemRef {
    ItemRef {
        project: "shop".into(),
        kind: ItemKind::Epic,
        key: "SH-1".into(),
        component: "web".into(),
        epic: None,
    }
}

fn story(key: &str) -> ItemRef {
    ItemRef {
        project: "shop".into(),
        kind: ItemKind::Story,
        key: key.into(),
        component: "web".into(),
        epic: (key != "SH-5").then(|| "SH-1".to_owned()),
    }
}

/// The facts of the item with this key. A macro, so that the `expect` sits in the test.
macro_rules! item {
    ($facts:expr, $key:expr) => {
        $facts
            .items
            .iter()
            .find(|i| i.item.key == $key)
            .expect("the item is in the facts")
    };
}

/// The next tries of the account's holds on starts: none without one, `None` for one that waits for
/// a restart.
fn account_tries(facts: &Facts) -> Vec<Option<i64>> {
    facts
        .holds
        .iter()
        .filter(|h| h.place == Place::Claude && h.kind == StepKind::Start)
        .map(|h| h.next_try)
        .collect()
}

fn hash_of(poll: &Poll, key: &str) -> String {
    poll.items
        .iter()
        .find(|p| p.item.key == key)
        .map(|p| p.hash.clone())
        .unwrap_or_default()
}

fn new_run(item: &ItemRef, role: Role, attempt: u8) -> NewRun {
    let id = RunId::new();
    NewRun {
        id,
        item: item.clone(),
        role,
        attempt,
        kit_ref: "v1".into(),
        kit_version: "1.2.0".into(),
        branch: format!("loom/{}", item.key),
        base_commit: "base".into(),
        inputs: RunInputs {
            prompt: "go".into(),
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
                url: "https://example.test/o/r".into(),
                slug: "o/r".into(),
                default_branch: "main".into(),
            },
            mounts: vec![],
            plan_files: Vec::new(),
        },
    }
}

fn end(cause: StopCause, verdict: Option<&Report>) -> RunEnd {
    RunEnd {
        stop_cause: cause,
        verdict: verdict.and_then(|r| serde_json::to_value(r).ok()),
        cli_version: None,
        image_id: None,
        head_commit: None,
        worked: true,
    }
}

fn escalation() -> DeciderCall {
    DeciderCall {
        seq: 1,
        ask: AskDecider {
            kind: AskKind::Question,
            question: "which?".into(),
            context: "c".into(),
            options: vec![],
            recommendation: None,
            reason: None,
            document: None,
        },
        reply: Some(DeciderReply {
            outcome: Outcome::Escalated,
            answer: "ask Jann".into(),
            reasons: vec![],
            decided_by: DecidedBy::Decider,
        }),
        error: None,
        story: "ED-1".into(),
        document_sha256: None,
        document: None,
        builder_check: None,
        at: OffsetDateTime::now_utc(),
        unanswered: false,
    }
}

fn passing() -> Report {
    Report::default()
}

fn failing() -> Report {
    Report {
        failures: vec![Finding {
            check: Check::Role,
            what: "the push is missing".into(),
        }],
        notes: vec![],
    }
}

#[tokio::test]
async fn every_item_of_the_poll_is_a_fact_and_a_new_item_is_changed_until_it_is_seen() -> TestResult
{
    let env = Env::new().await?;
    let poll = env.poller.poll().await?;
    let facts = env.facts_of(&poll, &HashSet::new()).await?;
    assert_eq!(facts.items.len(), 5);
    assert_eq!((facts.max_runs, facts.now, facts.running), (1, 1_000, 0));
    assert_eq!(facts.holds, vec![]);
    assert_eq!(
        facts.places,
        Places {
            planning_repo: REPO.into(),
            kit_repo: Some(KIT.into()),
        }
    );
    for fact in &facts.items {
        assert_eq!(fact.status, None, "{}", fact.item.key);
        assert!(fact.changed, "{}", fact.item.key);
        assert_eq!(fact.component, ComponentStatus::Active);
        assert_eq!(fact.repository, Ok("shop/web".to_owned()));
        assert_eq!(fact.runs.len(), 0);
        assert_eq!(fact.pr, None);
        assert_eq!(fact.intake, None);
    }
    assert_eq!(item!(&facts, "SH-1").mark, Mark::Ready);
    assert_eq!(item!(&facts, "SH-1").slicing, SlicingMode::Auto);

    env.stores
        .seen
        .set("shop", "SH-5", &hash_of(&poll, "SH-5"))
        .await?;
    let facts = env.facts_of(&poll, &HashSet::new()).await?;
    assert!(!item!(&facts, "SH-5").changed);
    assert!(item!(&facts, "SH-3").changed);

    // The planning repo changes: the story is changed again, the others are not.
    let text = env
        .world
        .read(WISHLIST)?
        .replace("Keep a wishlist", "Keep wishlists");
    env.world.write(WISHLIST, &text)?;
    env.world.push("docs: reword")?;
    env.stores
        .seen
        .set("shop", "SH-3", &hash_of(&poll, "SH-3"))
        .await?;
    let facts = env.facts().await?;
    assert!(item!(&facts, "SH-5").changed);
    assert!(!item!(&facts, "SH-3").changed);
    env.finish().await
}

#[tokio::test]
async fn the_facts_feed_the_reconciler_new_ready_items_enter_intake() -> TestResult {
    let env = Env::new().await?;
    let facts = env.facts().await?;
    let steps = next_steps(&facts);
    assert!(
        steps.contains(&Step::IntakeEpic { epic: epic() }),
        "{steps:#?}"
    );
    assert!(
        steps.contains(&Step::IntakeStory {
            story: story("SH-5")
        }),
        "{steps:#?}"
    );
    env.finish().await
}

#[tokio::test]
async fn a_story_waits_for_its_dependencies_until_they_are_merged() -> TestResult {
    let env = Env::new().await?;
    let text = env.world.read(CLEAR)?.replace(
        "loom: ready",
        "loom: ready\nafter: [story-add, story-remove]",
    );
    env.world.write(CLEAR, &text)?;
    env.world.push("docs: dependencies")?;
    let facts = env.facts().await?;
    assert_eq!(item!(&facts, "SH-4").waits_for, ["SH-2", "SH-3"]);
    assert_eq!(item!(&facts, "SH-2").waits_for, Vec::<String>::new());
    assert_eq!(item!(&facts, "SH-1").waits_for, Vec::<String>::new());

    env.go(&epic(), Target::Epic(EpicState::Intake), "e1")
        .await?;
    env.go(&epic(), Target::Epic(EpicState::Active), "e2")
        .await?;
    let to_merged = [
        StoryState::Queued,
        StoryState::Refining,
        StoryState::Refined,
        StoryState::Implementing,
        StoryState::InReview,
        StoryState::Merged,
    ];
    env.walk(&story("SH-2"), &to_merged).await?;
    env.walk(&story("SH-3"), &to_merged[..5]).await?;
    let facts = env.facts().await?;
    // Merged is done; in review is not.
    assert_eq!(item!(&facts, "SH-4").waits_for, ["SH-3"]);
    env.walk(&story("SH-3"), &[StoryState::Merged]).await?;
    let facts = env.facts().await?;
    assert_eq!(item!(&facts, "SH-4").waits_for, Vec::<String>::new());
    assert_eq!(
        item!(&facts, "SH-2").status.map(ItemStatus::name),
        Some("merged")
    );
    env.finish().await
}

#[tokio::test]
async fn compliance_and_the_component_status_are_gathered() -> TestResult {
    let env = Env::new().await?;
    let text = env
        .world
        .read(WISHLIST)?
        .replace("loom: ready", "loom: ready\norigin: compliance");
    env.world.write(WISHLIST, &text)?;
    env.world.push("docs: compliance story")?;
    env.stores
        .components
        .change(&PauseRequest {
            component: ComponentRef {
                project: "shop".into(),
                component: "web".into(),
            },
            change: PauseChange::Pause(PauseCause::Jann),
            actor: Actor::Jann,
            idempotency_key: "p1".into(),
        })
        .await?;
    let facts = env.facts().await?;
    assert_eq!(item!(&facts, "SH-5").purpose, RunPurpose::Compliance);
    assert_eq!(item!(&facts, "SH-2").purpose, RunPurpose::Other);
    assert_eq!(
        item!(&facts, "SH-2").component,
        ComponentStatus::Paused {
            causes: vec![PauseCause::Jann]
        }
    );
    env.finish().await
}

#[tokio::test]
async fn runs_carry_how_they_ended_oldest_first() -> TestResult {
    let env = Env::new().await?;
    let target = story("SH-2");
    env.go(&epic(), Target::Epic(EpicState::Intake), "e1")
        .await?;
    env.go(&epic(), Target::Epic(EpicState::Active), "e2")
        .await?;
    env.walk(&target, &[StoryState::Queued]).await?;
    let runs = &env.stores.runs;

    let passed = new_run(&target, Role::Refiner, 1);
    let failed = new_run(&target, Role::Refiner, 2);
    let limited = new_run(&target, Role::Implementer, 1);
    let escalated = new_run(&target, Role::Implementer, 1);
    let alive = new_run(&target, Role::Implementer, 1);
    let left = new_run(&target, Role::Implementer, 1);
    for run in [&passed, &failed, &limited, &escalated, &alive, &left] {
        runs.start(run).await?;
    }
    runs.end(passed.id, &end(StopCause::Completed, Some(&passing())))
        .await?;
    runs.end(failed.id, &end(StopCause::Completed, Some(&failing())))
        .await?;
    runs.end(
        limited.id,
        &end(
            StopCause::RateLimited {
                resets_at: Some(RESET),
            },
            None,
        ),
    )
    .await?;
    runs.end(escalated.id, &end(StopCause::Completed, Some(&passing())))
        .await?;
    runs.call(escalated.id, &escalation()).await?;
    for run in [&passed, &failed, &escalated] {
        runs.captured(run.id, "abc", "d1", &serde_json::json!([]))
            .await?;
    }
    runs.close(limited.id).await?;

    let poll = env.poller.poll().await?;
    let running = HashSet::from([alive.id]);
    let facts = env.facts_of(&poll, &running).await?;
    let got = &item!(&facts, "SH-2").runs;
    let outcomes: Vec<(RunOutcome, u8)> =
        got.iter().map(|r| (r.outcome.clone(), r.attempt)).collect();
    assert_eq!(
        got.iter().map(|r| r.id).collect::<Vec<_>>(),
        vec![
            passed.id,
            failed.id,
            limited.id,
            escalated.id,
            alive.id,
            left.id
        ]
    );
    assert_eq!(
        outcomes,
        vec![
            (RunOutcome::Passed, 1),
            (
                RunOutcome::Failed {
                    note: "Loom's check: the push is missing".into()
                },
                2
            ),
            (
                RunOutcome::NotCounted {
                    why: NotCounted::RateLimited {
                        resets_at: Some(RESET)
                    }
                },
                1
            ),
            (RunOutcome::Escalated, 1),
            (RunOutcome::Running, 1),
            // An implementer a restart left: what it did is kept before the next one starts.
            (RunOutcome::Unsettled, 1),
        ]
    );
    assert_eq!(got[0].role, Role::Refiner);
    // One run runs in this server.
    assert_eq!(facts.running, 1);
    // The rate limit holds the account, not a failed sign-in.
    assert_eq!(account_tries(&facts), [Some(RESET)]);
    // Every end is known but the open records'.
    let ended: Vec<bool> = got.iter().map(|r| r.ended_at.is_some()).collect();
    assert_eq!(ended, [true, true, true, true, false, false]);
    env.finish().await
}

// Every stage is stored, so the facts tell how far a run is, whichever process wrote it.
// AC: TU-05.4
#[tokio::test]
async fn a_completed_run_is_unsettled_until_it_is_captured_and_judged() -> TestResult {
    let env = Env::new().await?;
    let target = story("SH-5");
    env.walk(&target, &[StoryState::Queued]).await?;
    let run = new_run(&target, Role::Refiner, 1);
    let runs = &env.stores.runs;
    runs.start(&run).await?;
    runs.end(run.id, &end(StopCause::Completed, None)).await?;
    let outcome = async || -> Result<RunOutcome, TestError> {
        Ok(item!(&env.facts().await?, "SH-5").runs[0].outcome.clone())
    };
    assert_eq!(outcome().await?, RunOutcome::Unsettled);
    runs.captured(run.id, "abc", "d1", &serde_json::json!([]))
        .await?;
    assert_eq!(outcome().await?, RunOutcome::Unsettled);
    runs.set_verdict(run.id, &serde_json::to_value(passing())?)
        .await?;
    assert_eq!(outcome().await?, RunOutcome::Passed);
    runs.close(run.id).await?;
    assert_eq!(outcome().await?, RunOutcome::Passed);
    env.finish().await
}

#[tokio::test]
async fn auth_failed_counts_only_when_a_run_ended_so_since_the_server_started() -> TestResult {
    let mut env = Env::new().await?;
    let target = story("SH-5");
    env.walk(&target, &[StoryState::Queued]).await?;
    let old = new_run(&target, Role::Refiner, 1);
    env.stores.runs.start(&old).await?;
    let old_end = env
        .stores
        .runs
        .end(old.id, &end(StopCause::AuthFailed, None))
        .await?
        .ok_or("no run")?;
    // The server started after that run ended (both times by the database's clock).
    env.started = old_end + Duration::microseconds(1);
    assert_eq!(account_tries(&env.facts().await?), []);
    let recent = new_run(&target, Role::Refiner, 1);
    env.stores.runs.start(&recent).await?;
    env.stores
        .runs
        .end(recent.id, &end(StopCause::AuthFailed, None))
        .await?;
    let facts = env.facts().await?;
    // It waits for a restart.
    assert_eq!(account_tries(&facts), [None]);
    assert!(matches!(
        item!(&facts, "SH-5").runs.last().map(|r| &r.outcome),
        Some(RunOutcome::NotCounted {
            why: NotCounted::AuthFailed
        })
    ));
    env.finish().await
}

#[tokio::test]
async fn the_latest_rate_limit_holds_back_every_run_until_it_resets() -> TestResult {
    let env = Env::new().await?;
    let target = story("SH-5");
    env.walk(&target, &[StoryState::Queued]).await?;
    let known = new_run(&target, Role::Refiner, 1);
    env.stores.runs.start(&known).await?;
    env.stores
        .runs
        .end(
            known.id,
            &end(
                StopCause::RateLimited {
                    resets_at: Some(RESET),
                },
                None,
            ),
        )
        .await?;
    assert_eq!(account_tries(&env.facts().await?), [Some(RESET)]);
    // Its reset has come (the pass is at 1000): nothing is held.
    assert_eq!(account_tries(&env.facts_at(RESET).await?), []);
    // A later limit without a known reset waits one poll interval after its run ended; so does one
    // whose reset had passed by then.
    for resets_at in [None, Some(5_000)] {
        let unknown = new_run(&target, Role::Refiner, 1);
        env.stores.runs.start(&unknown).await?;
        let limited = end(StopCause::RateLimited { resets_at }, None);
        let ended = env
            .stores
            .runs
            .end(unknown.id, &limited)
            .await?
            .ok_or("no run")?;
        assert_eq!(
            account_tries(&env.facts().await?),
            [Some(ended.unix_timestamp() + 60)],
            "{resets_at:?}"
        );
    }
    env.finish().await
}

#[tokio::test]
async fn a_storys_pull_request_is_the_latest_recorded_one() -> TestResult {
    let env = Env::new().await?;
    let target = story("SH-5");
    env.walk(&target, &[StoryState::Queued]).await?;
    assert_eq!(item!(&env.facts().await?, "SH-5").pr, None);
    let first = new_run(&target, Role::Implementer, 1);
    let second = new_run(&target, Role::Implementer, 2);
    env.stores.runs.start(&first).await?;
    env.stores.runs.start(&second).await?;
    env.stores
        .runs
        .pr("jann/shop", 4, &target, first.id)
        .await?;
    env.stores
        .runs
        .pr("jann/shop", 6, &target, second.id)
        .await?;
    env.stores
        .runs
        .pr_state("jann/shop", 4, Stored::Closed)
        .await?;
    let pr = item!(&env.facts().await?, "SH-5")
        .pr
        .clone()
        .ok_or("no pr")?;
    assert_eq!(
        (pr.number, pr.run, pr.state.clone(), pr.verdict),
        (6, second.id, PrState::Open, None)
    );
    env.stores
        .runs
        .pr_state("jann/shop", 6, Stored::Merged)
        .await?;
    let pr = item!(&env.facts().await?, "SH-5")
        .pr
        .clone()
        .ok_or("no pr")?;
    assert_eq!(pr.state, PrState::Merged { commit: None });
    env.finish().await
}

#[tokio::test]
async fn an_epics_slicing_pull_request_carries_the_deciders_verdict_and_the_merge_commit()
-> TestResult {
    let env = Env::new().await?;
    env.go(&epic(), Target::Epic(EpicState::Intake), "e1")
        .await?;
    env.go(&epic(), Target::Epic(EpicState::Slicing), "e2")
        .await?;
    let run = new_run(&epic(), Role::Slicer, 1);
    env.stores.runs.start(&run).await?;
    env.stores
        .runs
        .end(run.id, &end(StopCause::Completed, Some(&passing())))
        .await?;
    env.stores.runs.pr(REPO, 7, &epic(), run.id).await?;
    let facts = env.facts().await?;
    let fact = item!(&facts, "SH-1");
    assert_eq!(fact.runs.len(), 1);
    assert_eq!(fact.runs[0].role, Role::Slicer);
    let pr = fact.pr.clone().ok_or("no pr")?;
    assert_eq!((pr.number, pr.state, pr.verdict), (7, PrState::Open, None));

    env.stores
        .verdicts
        .record_slicing(REPO, 7, &SlicingVerdict::Approved)
        .await?;
    env.stores
        .verdicts
        .record_slicing_merge(REPO, 7, "abc123")
        .await?;
    env.stores.runs.pr_state(REPO, 7, Stored::Merged).await?;
    let facts = env.facts().await?;
    let pr = item!(&facts, "SH-1").pr.clone().ok_or("no pr")?;
    assert_eq!(pr.verdict, Some(SlicingVerdict::Approved));
    assert_eq!(
        pr.state,
        PrState::Merged {
            commit: Some("abc123".into())
        }
    );
    // The slicer's run belongs to the epic, not to a story with the same key text.
    assert_eq!(item!(&facts, "SH-2").runs.len(), 0);
    env.finish().await
}

#[tokio::test]
async fn a_storys_text_is_no_change_of_its_epic_and_the_epics_file_is() -> TestResult {
    let env = Env::new().await?;
    let seen = env.poller.poll().await?;
    env.stores
        .seen
        .set("shop", "SH-1", &hash_of(&seen, "SH-1"))
        .await?;
    assert!(!item!(&env.facts_of(&seen, &HashSet::new()).await?, "SH-1").changed);

    // Jann rewords a story of the epic: the story changed, the epic did not (R-q).
    let text = env.world.read(ADD)?.replace("Add an item", "Put an item");
    env.world.write(ADD, &text)?;
    env.world.push("docs: reword a story")?;
    let facts = env.facts().await?;
    assert!(!item!(&facts, "SH-1").changed);
    assert!(item!(&facts, "SH-2").changed);

    // Jann's commit to the epic's own file is a change of the epic.
    let text = env
        .world
        .read(EPIC)?
        .replace("A shopper adds items", "A shopper puts items");
    env.world.write(EPIC, &text)?;
    env.world.push("docs: reword the epic")?;
    assert!(item!(&env.facts().await?, "SH-1").changed);
    env.finish().await
}

#[tokio::test]
async fn the_intake_verdict_counts_for_the_content_it_judged() -> TestResult {
    let env = Env::new().await?;
    let poll = env.poller.poll().await?;
    let accepted = IntakeVerdict::AcceptedWithNotes { notes: "n".into() };
    env.stores
        .verdicts
        .record_intake(
            "shop",
            ItemKind::Story,
            "SH-5",
            &hash_of(&poll, "SH-5"),
            &poll.head,
            &accepted,
        )
        .await?;
    env.stores
        .verdicts
        .record_intake(
            "shop",
            ItemKind::Story,
            "SH-2",
            &hash_of(&poll, "SH-2"),
            &poll.head,
            &accepted,
        )
        .await?;
    env.stores
        .verdicts
        .record_intake(
            "shop",
            ItemKind::Epic,
            "SH-1",
            &hash_of(&poll, "SH-1"),
            &poll.head,
            &IntakeVerdict::Accepted,
        )
        .await?;
    // Never seen before: only the backlog story and the epic have a state to ask about.
    env.go(&epic(), Target::Epic(EpicState::Intake), "e1")
        .await?;
    let facts = env.facts_of(&poll, &HashSet::new()).await?;
    assert_eq!(item!(&facts, "SH-5").intake, Some(accepted.clone()));
    // The epic's verdict is older than its move to intake: it does not count.
    assert_eq!(item!(&facts, "SH-1").intake, None);
    env.stores
        .verdicts
        .record_intake(
            "shop",
            ItemKind::Epic,
            "SH-1",
            &hash_of(&poll, "SH-1"),
            &poll.head,
            &IntakeVerdict::Accepted,
        )
        .await?;
    let facts = env.facts_of(&poll, &HashSet::new()).await?;
    assert_eq!(item!(&facts, "SH-1").intake, Some(IntakeVerdict::Accepted));
    // A story in the loop has no intake to ask about.
    env.go(&epic(), Target::Epic(EpicState::Active), "e2")
        .await?;
    env.walk(&story("SH-2"), &[StoryState::Queued]).await?;
    let facts = env.facts_of(&poll, &HashSet::new()).await?;
    assert_eq!(item!(&facts, "SH-2").intake, None);

    // Other content, no verdict.
    let text = env
        .world
        .read(WISHLIST)?
        .replace("Keep a wishlist", "Keep wishlists");
    env.world.write(WISHLIST, &text)?;
    env.world.push("docs: reword")?;
    let facts = env.facts().await?;
    assert_eq!(item!(&facts, "SH-5").intake, None);
    env.finish().await
}

#[tokio::test]
async fn an_item_gone_from_the_planning_repo_is_dropped() -> TestResult {
    let env = Env::new().await?;
    env.go(&epic(), Target::Epic(EpicState::Intake), "e1")
        .await?;
    env.go(&epic(), Target::Epic(EpicState::Active), "e2")
        .await?;
    env.walk(&story("SH-5"), &[StoryState::Queued]).await?;
    env.walk(&story("SH-2"), &[StoryState::Queued]).await?;
    env.world.remove(WISHLIST)?;
    env.world.push("docs: remove the wishlist story")?;
    let facts = env.facts().await?;
    let gone = item!(&facts, "SH-5");
    assert_eq!(gone.mark, Mark::Dropped);
    assert!(!gone.changed);
    assert_eq!(gone.item.epic, None);
    assert_eq!(gone.status.map(ItemStatus::name), Some("queued"));
    assert_eq!(item!(&facts, "SH-2").mark, Mark::Ready);
    env.finish().await
}

#[tokio::test]
async fn a_left_out_item_is_not_a_fact_and_nothing_is_called_gone_while_a_file_is_unread()
-> TestResult {
    let env = Env::new().await?;
    env.go(&epic(), Target::Epic(EpicState::Intake), "e1")
        .await?;
    env.go(&epic(), Target::Epic(EpicState::Active), "e2")
        .await?;
    for key in ["SH-2", "SH-3", "SH-5"] {
        env.walk(&story(key), &[StoryState::Queued]).await?;
    }
    // SH-3's file no longer parses, so no item is made of it; SH-5's file is gone.
    env.world.remove(WISHLIST)?;
    let text = env
        .world
        .read(REMOVE)?
        .replace("type: story", "type: [story");
    env.world.write(REMOVE, &text)?;
    // SH-4 has an error `loom plan check` reports: it is left out under its key.
    let text = env
        .world
        .read(CLEAR)?
        .replace("covers: [\"R1\"]", "covers: [\"R9\"]");
    env.world.write(CLEAR, &text)?;
    env.world.push("docs: remove and break")?;
    let poll = env.poller.poll().await?;
    assert!(
        poll.skipped.iter().any(|s| s.key.is_none()),
        "{:#?}",
        poll.skipped
    );
    let facts = env.facts_of(&poll, &HashSet::new()).await?;
    let keys: Vec<&str> = facts.items.iter().map(|i| i.item.key.as_str()).collect();
    // The epic and SH-2 stay; SH-3 and SH-5 are not called gone because a file is unread.
    assert!(keys.contains(&"SH-1") && keys.contains(&"SH-2"), "{keys:?}");
    assert!(
        !keys.contains(&"SH-3") && !keys.contains(&"SH-5"),
        "{keys:?}"
    );
    assert_eq!(item!(&facts, "SH-2").mark, Mark::Ready);
    env.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_run_interrupted_after_it_passed_is_uncounted_and_starts_again_with_its_attempt()
-> TestResult {
    let env = Env::new().await?;
    let target = story("SH-2");
    env.go(&epic(), Target::Epic(EpicState::Intake), "e1")
        .await?;
    env.go(&epic(), Target::Epic(EpicState::Active), "e2")
        .await?;
    env.walk(&target, &[StoryState::Queued, StoryState::Refining])
        .await?;
    let run = new_run(&target, Role::Refiner, 1);
    env.stores.runs.start(&run).await?;
    env.stores
        .runs
        .end(run.id, &end(StopCause::Completed, Some(&passing())))
        .await?;
    let none = serde_json::json!([]);
    env.stores.runs.captured(run.id, "abc", "d1", &none).await?;
    let facts = env.facts().await?;
    assert_eq!(item!(&facts, "SH-2").runs[0].outcome, RunOutcome::Passed);

    // Its work was lost with its clone in a restart.
    env.stores.runs.interrupt(run.id).await?;

    let facts = env.facts().await?;
    let runs = &item!(&facts, "SH-2").runs;
    assert_eq!(
        runs[0].outcome,
        RunOutcome::NotCounted {
            why: NotCounted::Interrupted
        }
    );
    let steps = next_steps(&facts);
    assert!(
        steps.iter().any(|s| matches!(
            s,
            Step::StartRun { item, role: Role::Refiner, attempt: 1 }
                if item.key == "SH-2"
        )),
        "{steps:?}"
    );
    env.finish().await
}

// A crash after the decider escalated: a person has to look, and a new run would only reach the same
// escalation again (R-e). Its checkpoint is captured first, before the recovery marked the record and
// after it.
// AC: TU-05.4
#[tokio::test]
async fn an_escalated_run_that_a_restart_interrupted_stays_escalated() -> TestResult {
    let env = Env::new().await?;
    env.go(&epic(), Target::Epic(EpicState::Intake), "e1")
        .await?;
    env.go(&epic(), Target::Epic(EpicState::Active), "e2")
        .await?;
    env.walk(&story("SH-2"), &[StoryState::Queued, StoryState::Refining])
        .await?;
    let run = new_run(&story("SH-2"), Role::Refiner, 1);
    env.stores.runs.start(&run).await?;
    env.stores.runs.call(run.id, &escalation()).await?;
    let poll = env.poller.poll().await?;

    let running = HashSet::from([run.id]);
    let facts = env.facts_of(&poll, &running).await?;
    assert_eq!(item!(&facts, "SH-2").runs[0].outcome, RunOutcome::Running);
    let left_open = env.facts_of(&poll, &HashSet::new()).await?;
    assert_eq!(
        item!(&left_open, "SH-2").runs[0].outcome,
        RunOutcome::Unsettled
    );

    env.stores.runs.interrupt(run.id).await?;
    env.stores
        .runs
        .end(run.id, &end(StopCause::Cancelled, None))
        .await?;
    let recovered = env.facts_of(&poll, &HashSet::new()).await?;
    assert_eq!(
        item!(&recovered, "SH-2").runs[0].outcome,
        RunOutcome::Unsettled
    );
    let none = serde_json::json!([]);
    env.stores.runs.captured(run.id, "abc", "d1", &none).await?;
    let captured = env.facts_of(&poll, &HashSet::new()).await?;
    assert_eq!(
        item!(&captured, "SH-2").runs[0].outcome,
        RunOutcome::Escalated
    );
    env.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_stored_hold_is_a_fact_until_it_ends() -> TestResult {
    let env = Env::new().await?;
    let host = Fault::new(Place::Host, "podman is gone");
    let hold = env
        .holds
        .fail(&host, StepKind::Settle, NextTry::Gap, 900)
        .await?;
    assert_eq!(env.facts().await?.holds, vec![hold]);
    env.holds.end(&Place::Host, StepKind::Settle).await?;
    assert_eq!(env.facts().await?.holds, vec![]);
    env.finish().await
}

// What the growing wait is made of: when a run ended, and whether it cost something.
// AC: TU-05.4
#[tokio::test]
async fn a_run_tells_when_it_ended_and_whether_its_worker_had_begun() -> TestResult {
    let env = Env::new().await?;
    let target = story("SH-5");
    env.walk(&target, &[StoryState::Queued]).await?;
    let causes = [
        StopCause::Loom {
            fault: Fault::new(Place::Host, "podman lost it"),
            worked: true,
        },
        StopCause::Cancelled,
        StopCause::NoPrice {
            model: "m".to_owned(),
        },
        StopCause::AuthFailed,
    ];
    let mut want = Vec::new();
    for cause in causes {
        for worked in [true, false] {
            let run = new_run(&target, Role::Refiner, 1);
            env.stores.runs.start(&run).await?;
            let over = RunEnd {
                worked,
                ..end(cause.clone(), None)
            };
            let ended = env.stores.runs.end(run.id, &over).await?.ok_or("no run")?;
            // Losing its work afterwards changes nothing of what it cost.
            env.stores.runs.interrupt(run.id).await?;
            want.push((Some(ended.unix_timestamp()), worked));
        }
    }
    // A record without an end, of a server that is gone: it is not known, so it counts.
    let left = new_run(&target, Role::Refiner, 1);
    env.stores.runs.start(&left).await?;
    want.push((None, true));

    let facts = env.facts().await?;
    let got: Vec<(Option<i64>, bool)> = item!(&facts, "SH-5")
        .runs
        .iter()
        .map(|r| (r.ended_at, r.worked))
        .collect();
    assert_eq!(got, want);
    env.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn an_item_whose_component_names_no_repository_says_why() -> TestResult {
    let env = Env::new().await?;
    let target = story("SH-5");
    env.walk(&target, &[StoryState::Queued]).await?;
    let gone = ItemRef {
        key: "SH-99".into(),
        component: "gone".into(),
        ..target
    };
    env.walk(&gone, &[StoryState::Queued]).await?;
    let path = "components/web/component.toml";
    let text = env
        .world
        .read(path)?
        .replace("git@example.com:shop/web.git", "web");
    env.world.write(path, &text)?;
    env.world.push("chore: a bad URL")?;
    let facts = env.facts().await?;
    let why = |key: &str| item!(&facts, key).repository.clone().err();
    assert!(why("SH-5").is_some_and(|w| w.contains("`web` names no owner")));
    assert!(why("SH-99").is_some_and(|w| w.contains("not in the planning repo")));
    env.finish().await
}
