//! Behaviour tests of the state sync: the fixture and one flush against a real git remote.

mod common;
#[path = "common/hooks.rs"]
mod hooks;
#[path = "common/world.rs"]
mod world;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::{BRANCH, TestError, git, posix};
use hooks::write_hook;
use loom::state_sync::{
    BoxFuture, Clock, FlushOutcome, StateSync, SyncConfig, SyncError, SystemClock,
};
use loom_core::state::{Actor, Cause, EpicState, ItemKind, ItemRef, StoryState};
use loom_plan::{Severity, check, read};
use loom_store::state::{MoveRequest, StateStore, Target};
use loom_store::testing::TestDb;
use world::World;

const PROJECT: &str = "shop";
const STATE_FILE: &str = "_state/web/SH-1.toml";
const ENGINEERING: &str = "components/web/directives/engineering.md";

// AC: TU-02.3
#[test]
fn fixture_passes_check() -> TestResult {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/planning");
    let repo = read(&root)?;
    let errors: Vec<_> = check(&repo)
        .into_iter()
        .filter(|f| f.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
    Ok(())
}

type TestResult = Result<(), TestError>;

fn item(kind: ItemKind, key: &str, epic: Option<&str>) -> ItemRef {
    ItemRef {
        project: PROJECT.into(),
        kind,
        key: key.into(),
        component: "web".into(),
        epic: epic.map(str::to_owned),
    }
}

fn mv(of: ItemRef, target: Target, idem: &str) -> MoveRequest {
    MoveRequest {
        item: of,
        to: target,
        actor: Actor::Loom,
        cause: Cause::Scripted { note: "t".into() },
        idempotency_key: idem.into(),
    }
}

/// Epic SH-1 to active, story SH-2 queued.
async fn two_moves(state: &StateStore) -> TestResult {
    let epic = item(ItemKind::Epic, "SH-1", None);
    state
        .apply(&mv(epic.clone(), Target::Epic(EpicState::Intake), "a"))
        .await?;
    state
        .apply(&mv(epic, Target::Epic(EpicState::Active), "b"))
        .await?;
    let child = item(ItemKind::Story, "SH-2", Some("SH-1"));
    state
        .apply(&mv(child, Target::Story(StoryState::Queued), "c"))
        .await?;
    Ok(())
}

struct Fixture {
    db: TestDb,
    world: World,
    store: StateStore,
    sync: StateSync,
}

fn config(world: &World, project: &str) -> SyncConfig {
    SyncConfig {
        project: project.into(),
        clone: world.sync.clone(),
        remote: "origin".into(),
        branch: BRANCH.into(),
        interval: Duration::from_secs(60),
    }
}

async fn fixture() -> Result<Fixture, TestError> {
    let db = TestDb::create().await?;
    let world = World::new()?;
    let store = StateStore::new(db.pool().clone());
    let sync = StateSync::new(
        store.clone(),
        config(&world, PROJECT),
        Arc::new(SystemClock),
    );
    Ok(Fixture {
        db,
        world,
        store,
        sync,
    })
}

/// No error finding in a fresh checkout of the remote.
fn remote_passes_check(world: &World) -> TestResult {
    let tmp = tempfile::tempdir()?;
    let checkout = tmp.path().join("checkout");
    git(
        tmp.path(),
        &["clone", "-q", &posix(&world.remote), &posix(&checkout)],
    )?;
    let errors: Vec<_> = check(&read(&checkout)?)
        .into_iter()
        .filter(|f| f.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn flush_commits_the_state() -> TestResult {
    let f = fixture().await?;
    let base = f.world.head()?;
    two_moves(&f.store).await?;

    let outcome = f.sync.flush().await?;

    assert!(
        matches!(outcome, FlushOutcome::Committed { files: 1, .. }),
        "{outcome:?}"
    );
    let text = f.world.show(STATE_FILE)?;
    assert!(text.contains("SH-2"), "{text}");
    assert_eq!(f.world.paths_since(&base, "loom")?, [STATE_FILE]);
    let message = git(&f.world.remote, &["log", "-1", "--format=%s%n%b", BRANCH])?;
    assert_eq!(
        message,
        "chore(state): mirror Loom's state\n1 files changed"
    );
    remote_passes_check(&f.world)?;
    f.db.drop_db().await?;
    Ok(())
}

/// A clock stopped at 2001-01-01T00:00:00Z.
struct FixedClock;

const FIXED_SECONDS: u64 = 978_307_200;

impl Clock for FixedClock {
    fn now(&self) -> std::time::SystemTime {
        std::time::UNIX_EPOCH + Duration::from_secs(FIXED_SECONDS)
    }

    fn sleep(&self, _d: Duration) -> BoxFuture<'_, ()> {
        Box::pin(async {})
    }
}

// AC: TU-02.3
#[tokio::test]
async fn the_commit_carries_the_clock_as_author_date() -> TestResult {
    let f = fixture().await?;
    two_moves(&f.store).await?;
    let sync = StateSync::new(
        f.store.clone(),
        config(&f.world, PROJECT),
        Arc::new(FixedClock),
    );
    sync.flush().await?;
    let at = git(&f.world.remote, &["log", "-1", "--format=%at", BRANCH])?;
    assert_eq!(at, FIXED_SECONDS.to_string());
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn nothing_changed_no_commit() -> TestResult {
    let f = fixture().await?;
    two_moves(&f.store).await?;
    f.sync.flush().await?;
    let head = f.world.head()?;

    let outcome = f.sync.flush().await?;

    assert_eq!(outcome, FlushOutcome::Unchanged);
    assert_eq!(f.world.head()?, head);
    f.db.drop_db().await?;
    Ok(())
}

/// A `pre-push` hook for the sync's clone that, on its first run only, pushes a commit by
/// "jann" to `ENGINEERING`, so that Loom's push is a non-fast-forward.
fn jann_pushes_first_time(world: &World) -> TestResult {
    let marker = world.sync.join(".git").join("jann-pushed");
    let script = format!(
        "#!/bin/sh\n\
         [ -e '{marker}' ] && exit 0\n\
         touch '{marker}'\n\
         unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE\n\
         cd '{jann}' || exit 1\n\
         git pull -q --ff-only origin {BRANCH} || exit 1\n\
         echo 'jann was here' >> {ENGINEERING}\n\
         git add -A && git commit -q -m 'docs: jann' || exit 1\n\
         git push -q origin HEAD:{BRANCH} || exit 1\n\
         exit 0\n",
        marker = posix(&marker),
        jann = posix(&world.jann),
    );
    write_hook(&world.sync.join(".git").join("hooks"), "pre-push", &script)
}

// AC: TU-02.3
#[tokio::test]
async fn jann_pushed_meanwhile() -> TestResult {
    let f = fixture().await?;
    let base = f.world.head()?;
    two_moves(&f.store).await?;
    jann_pushes_first_time(&f.world)?;

    let outcome = f.sync.flush().await?;

    assert!(
        matches!(outcome, FlushOutcome::Committed { .. }),
        "{outcome:?}"
    );
    git(
        &f.world.jann,
        &["pull", "-q", "--ff-only", "origin", BRANCH],
    )?;
    // His blob as he committed it, not his working copy (which may have CRLF endings).
    let his = git(&f.world.jann, &["show", &format!("HEAD:{ENGINEERING}")])?;
    assert!(his.ends_with("jann was here"), "{his}");
    assert_eq!(f.world.show(ENGINEERING)?, his);
    assert_eq!(f.world.paths_since(&base, "loom")?, [STATE_FILE]);
    assert_eq!(f.world.paths_since(&base, "jann")?, [ENGINEERING]);
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn rejected_five_times() -> TestResult {
    let f = fixture().await?;
    two_moves(&f.store).await?;
    write_hook(
        &f.world.remote.join("hooks"),
        "pre-receive",
        "#!/bin/sh\necho 'no pushes today' >&2\nexit 1\n",
    )?;
    let head = f.world.head()?;

    let outcome = f.sync.flush().await;

    assert!(
        matches!(outcome, Err(SyncError::PushRejected { attempts: 5 })),
        "{outcome:?}"
    );
    assert_eq!(f.world.head()?, head);
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn deleted_story_leaves_state() -> TestResult {
    let f = fixture().await?;
    two_moves(&f.store).await?;
    f.store
        .apply(&mv(
            item(ItemKind::Story, "SH-4", Some("SH-1")),
            Target::Story(StoryState::Queued),
            "d",
        ))
        .await?;
    f.sync.flush().await?;
    assert!(f.world.show(STATE_FILE)?.contains("SH-4"));

    f.world.jann_pushes(&[(
        "components/web/initiative-shop/tickets/epic-cart/tickets/story-clear.md",
        None,
    )])?;
    let outcome = f.sync.flush().await?;

    assert!(
        matches!(outcome, FlushOutcome::Committed { .. }),
        "{outcome:?}"
    );
    let text = f.world.show(STATE_FILE)?;
    assert!(text.contains("SH-2") && !text.contains("SH-4"), "{text}");
    remote_passes_check(&f.world)?;
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn hand_edited_state_is_overwritten() -> TestResult {
    let f = fixture().await?;
    two_moves(&f.store).await?;
    f.sync.flush().await?;
    let good = f.world.show(STATE_FILE)?;

    f.world.jann_pushes(&[
        (STATE_FILE, Some("# edited by hand\n")),
        ("_state/web/stray.toml", Some("# stray\n")),
    ])?;
    let outcome = f.sync.flush().await?;

    assert!(
        matches!(outcome, FlushOutcome::Committed { files: 2, .. }),
        "{outcome:?}"
    );
    assert_eq!(f.world.show(STATE_FILE)?, good);
    let listed = git(
        &f.world.remote,
        &["ls-tree", "-r", "--name-only", BRANCH, "_state"],
    )?;
    assert_eq!(listed, STATE_FILE);
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn unreachable_remote() -> TestResult {
    let f = fixture().await?;
    two_moves(&f.store).await?;
    let away = f.world.remote.with_extension("away");
    fs::rename(&f.world.remote, &away)?;

    let outcome = f.sync.flush().await;
    assert!(matches!(outcome, Err(SyncError::Git(_))), "{outcome:?}");

    fs::rename(&away, &f.world.remote)?;
    let outcome = f.sync.flush().await?;
    assert!(
        matches!(outcome, FlushOutcome::Committed { .. }),
        "{outcome:?}"
    );
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn another_project_is_refused_and_state_kept() -> TestResult {
    let f = fixture().await?;
    two_moves(&f.store).await?;
    f.sync.flush().await?;
    let head = f.world.head()?;

    let other = StateSync::new(
        f.store.clone(),
        config(&f.world, "other"),
        Arc::new(SystemClock),
    );
    let outcome = other.flush().await;
    assert!(
        matches!(&outcome, Err(SyncError::ProjectMismatch { found: Some(id), .. }) if id == "shop"),
        "{outcome:?}"
    );
    assert_eq!(f.world.head()?, head);

    // A repo whose loom.toml is gone is refused as well, and `_state/` stays.
    f.world.jann_pushes(&[("loom.toml", None)])?;
    let head_after_jann = f.world.head()?;
    let outcome = f.sync.flush().await;
    assert!(matches!(outcome, Err(SyncError::Read(_))), "{outcome:?}");
    assert_ne!(head, head_after_jann);
    assert_eq!(f.world.head()?, head_after_jann);
    assert!(f.world.show(STATE_FILE)?.contains("SH-2"));
    f.db.drop_db().await?;
    Ok(())
}
