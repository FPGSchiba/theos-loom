//! Behaviour tests of the widened state sync: component mirrors and compliance stories (P06 §5.11).

mod common;
#[path = "common/world.rs"]
mod world;
#[path = "common/world_ops.rs"]
mod world_ops;

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use common::{BRANCH, TestError, git};
use loom::state_sync::{FlushOutcome, StateSync, SyncConfig, SyncError, SystemClock};
use loom_core::component::{ComponentRef, PauseCause, StoryKind};
use loom_core::state::Actor;
use loom_store::component::{
    ComplianceStory, ComponentStore, NewComplianceStory, PauseChange, PauseRequest, StoryClose,
};
use loom_store::state::StateStore;
use loom_store::testing::TestDb;
use world::World;

const PROJECT: &str = "shop";
const MIRROR: &str = "_state/web/component.toml";
const FIRST: &str = "components/web/backlog/story-compliance-files-1.md";
const SECOND: &str = "components/web/backlog/story-compliance-files-2.md";
const STORY_TEXT: &str = "---\ntype: story\ntitle: \"Restore the repo contract: Secrets\"\nkey: SH-9\norigin: compliance\nloom: ready\n---\n\n# Restore\n\n## Requirements\n\n1. **R10 Secrets**\n   **Given** a\n   **When** b\n   **Then** `loom audit` passes Secrets\n";

type TestResult = Result<(), TestError>;

struct Fixture {
    db: TestDb,
    world: World,
    components: ComponentStore,
    sync: StateSync,
}

fn web() -> ComponentRef {
    ComponentRef {
        project: PROJECT.into(),
        component: "web".into(),
    }
}

async fn fixture() -> Result<Fixture, TestError> {
    let db = TestDb::create().await?;
    let world = World::new()?;
    let components = ComponentStore::new(db.pool().clone());
    let config = SyncConfig {
        project: PROJECT.into(),
        clone: world.sync.clone(),
        remote: "origin".into(),
        branch: BRANCH.into(),
        interval: Duration::ZERO,
    };
    let sync = StateSync::new(
        StateStore::new(db.pool().clone()),
        config,
        Arc::new(SystemClock),
    )
    .with_components(components.clone());
    Ok(Fixture {
        db,
        world,
        components,
        sync,
    })
}

async fn record(f: &Fixture, text: &str) -> Result<ComplianceStory, TestError> {
    Ok(f.components
        .open_story(&NewComplianceStory {
            component: web(),
            kind: StoryKind::Files,
            key: "SH-9".into(),
            rules: BTreeSet::from(["R10".to_owned()]),
            text: text.to_owned(),
        })
        .await?)
}

async fn only_story(f: &Fixture) -> Result<ComplianceStory, TestError> {
    f.components
        .open_stories(&web())
        .await?
        .into_iter()
        .next()
        .ok_or_else(|| "no story".into())
}

async fn pause_web(f: &Fixture) -> TestResult {
    f.components
        .change(&PauseRequest {
            component: web(),
            change: PauseChange::Pause(PauseCause::Drift {
                rules: BTreeSet::from(["R10".to_owned()]),
            }),
            actor: Actor::Loom,
            idempotency_key: "p1".into(),
        })
        .await?;
    Ok(())
}

fn remote_has(world: &World, path: &str) -> bool {
    git(
        &world.remote,
        &["cat-file", "-e", &format!("{BRANCH}:{path}")],
    )
    .is_ok()
}

// AC: TU-06.4
#[tokio::test]
async fn flush_pushes_component_mirror_and_story() -> TestResult {
    let f = fixture().await?;
    pause_web(&f).await?;
    let story = record(&f, STORY_TEXT).await?;

    let outcome = f.sync.flush().await?;

    assert!(
        matches!(outcome, FlushOutcome::Committed { files: 2, .. }),
        "{outcome:?}"
    );
    assert!(f.world.show(MIRROR)?.contains("paused"));
    assert_eq!(f.world.show(FIRST)?, STORY_TEXT.trim_end());
    let message = git(&f.world.remote, &["log", "-1", "--format=%B", BRANCH])?;
    assert!(message.contains("SH-9"), "{message}");
    let pushed = only_story(&f).await?;
    assert_eq!(pushed.id, story.id);
    assert_eq!(pushed.path.as_deref(), Some(FIRST));
    let blob = git(
        &f.world.remote,
        &["rev-parse", &format!("{BRANCH}:{FIRST}")],
    )?;
    assert_eq!(pushed.blob.as_deref(), Some(blob.as_str()));
    assert!(pushed.pushed_at.is_some());
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn flush_takes_next_number_when_path_taken() -> TestResult {
    let f = fixture().await?;
    f.world.jann_pushes(&[(FIRST, Some("Jann's own file\n"))])?;
    record(&f, STORY_TEXT).await?;

    f.sync.flush().await?;

    assert_eq!(f.world.show(FIRST)?, "Jann's own file");
    assert_eq!(f.world.show(SECOND)?, STORY_TEXT.trim_end());
    assert_eq!(only_story(&f).await?.path.as_deref(), Some(SECOND));
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn flush_after_crash_finds_its_own_pushed_story() -> TestResult {
    let f = fixture().await?;
    f.world.jann_pushes(&[(FIRST, Some(STORY_TEXT))])?;
    record(&f, STORY_TEXT).await?;
    let base = f.world.head()?;

    let outcome = f.sync.flush().await?;

    assert_eq!(outcome, FlushOutcome::Unchanged);
    assert_eq!(f.world.head()?, base);
    assert!(!remote_has(&f.world, SECOND));
    let story = only_story(&f).await?;
    assert_eq!(story.path.as_deref(), Some(FIRST));
    assert!(story.pushed_at.is_some());
    Ok(())
}

/// Pushes the story, closes it as passed and returns the head before the next flush.
async fn pushed_and_passed(f: &Fixture) -> Result<(ComplianceStory, String), TestError> {
    record(f, STORY_TEXT).await?;
    f.sync.flush().await?;
    let story = only_story(f).await?;
    f.components.close(story.id, StoryClose::Passed).await?;
    Ok((story, f.world.head()?))
}

// AC: TU-06.4
#[tokio::test]
async fn flush_drops_untouched_passed_story() -> TestResult {
    let f = fixture().await?;
    let (story, _) = pushed_and_passed(&f).await?;

    f.sync.flush().await?;

    let text = f.world.show(FIRST)?;
    assert!(text.contains("\nstatus: dropped\n"), "{text}");
    assert!(text.contains("key: SH-9"), "{text}");
    assert_eq!(f.components.to_drop(PROJECT).await?.len(), 0);
    // Nothing is left to do: a second flush changes nothing.
    assert_eq!(f.sync.flush().await?, FlushOutcome::Unchanged);
    assert_eq!(story.path.as_deref(), Some(FIRST));
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn flush_drops_a_passed_story_whose_push_was_never_recorded() -> TestResult {
    let f = fixture().await?;
    let story = record(&f, STORY_TEXT).await?;
    // Loom pushed the story and stopped before recording it; then an audit passed.
    f.world.jann_pushes(&[(FIRST, Some(STORY_TEXT))])?;
    f.components.close(story.id, StoryClose::Passed).await?;

    f.sync.flush().await?;

    let text = f.world.show(FIRST)?;
    assert!(text.contains("\nstatus: dropped\n"), "{text}");
    assert_eq!(f.components.passed_unpushed(PROJECT).await?, []);
    assert_eq!(f.components.to_drop(PROJECT).await?, []);
    assert_eq!(f.sync.flush().await?, FlushOutcome::Unchanged);
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn flush_settles_a_passed_story_that_never_reached_git() -> TestResult {
    let f = fixture().await?;
    let story = record(&f, STORY_TEXT).await?;
    f.components.close(story.id, StoryClose::Passed).await?;
    let base = f.world.head()?;

    assert_eq!(f.sync.flush().await?, FlushOutcome::Unchanged);

    assert_eq!(f.world.head()?, base);
    assert!(!remote_has(&f.world, FIRST));
    assert_eq!(f.components.passed_unpushed(PROJECT).await?, []);
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn flush_leaves_a_story_jann_edited() -> TestResult {
    let f = fixture().await?;
    let (_, _) = pushed_and_passed(&f).await?;
    let edited = format!("{STORY_TEXT}\nJann added a line.\n");
    f.world.jann_pushes(&[(FIRST, Some(&edited))])?;
    let base = f.world.head()?;

    let outcome = f.sync.flush().await?;

    assert_eq!(outcome, FlushOutcome::Unchanged);
    assert_eq!(f.world.head()?, base);
    assert_eq!(f.world.show(FIRST)?, edited.trim_end());
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn flush_refuses_any_other_path() -> TestResult {
    let f = fixture().await?;
    let story = record(&f, STORY_TEXT).await?;
    let readme = git(
        &f.world.remote,
        &["rev-parse", &format!("{BRANCH}:README.md")],
    )?;
    f.components
        .mark_pushed(story.id, "README.md", &readme)
        .await?;
    f.components.close(story.id, StoryClose::Passed).await?;
    let base = f.world.head()?;

    let error = f.sync.flush().await.err();

    assert!(
        matches!(&error, Some(SyncError::OutsideState { paths }) if paths == &["README.md"]),
        "{error:?}"
    );
    assert_eq!(f.world.head()?, base);
    assert_eq!(f.world.paths_since(&base, "loom")?.len(), 0);
    assert!(!f.world.show("README.md")?.contains("dropped"));
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn flush_records_a_drop_that_reached_main_unrecorded() -> TestResult {
    let f = fixture().await?;
    let (story, _) = pushed_and_passed(&f).await?;
    f.sync.flush().await?;
    // Loom's drop reached `main`, then Loom stopped before recording it.
    sqlx::query("update compliance_stories set dropped_in_git = false where id = $1")
        .bind(story.id)
        .execute(f.db.pool())
        .await?;
    assert_eq!(f.components.to_drop(PROJECT).await?.len(), 1);
    let base = f.world.head()?;

    assert_eq!(f.sync.flush().await?, FlushOutcome::Unchanged);

    assert_eq!(f.world.head()?, base);
    assert_eq!(f.components.to_drop(PROJECT).await?, []);
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn flush_leaves_a_story_jann_deleted() -> TestResult {
    let f = fixture().await?;
    pushed_and_passed(&f).await?;
    f.world.jann_pushes(&[(FIRST, None)])?;
    let base = f.world.head()?;

    assert_eq!(f.sync.flush().await?, FlushOutcome::Unchanged);

    assert_eq!(f.world.head()?, base);
    assert!(!remote_has(&f.world, FIRST));
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn flush_refuses_a_story_of_a_component_that_is_no_folder_name() -> TestResult {
    let f = fixture().await?;
    let odd = |component: &str| NewComplianceStory {
        component: ComponentRef {
            project: PROJECT.into(),
            component: component.into(),
        },
        kind: StoryKind::Files,
        key: "SH-1".into(),
        rules: BTreeSet::from(["R10".to_owned()]),
        text: STORY_TEXT.to_owned(),
    };
    // One to push, and one closed as passed whose push was never recorded.
    f.components.open_story(&odd("a/b")).await?;
    let passed = f.components.open_story(&odd("c/d")).await?;
    f.components.close(passed.id, StoryClose::Passed).await?;
    let base = f.world.head()?;

    let error = f.sync.flush().await.err();

    assert!(
        matches!(&error, Some(SyncError::OutsideState { paths })
            if paths.iter().any(|p| p.starts_with("components/a/b/"))),
        "{error:?}"
    );
    assert_eq!(f.world.head()?, base);
    Ok(())
}
