//! Behaviour tests of the state sync: the fixture and one flush against a real git remote.

mod common;
#[path = "common/hooks.rs"]
mod hooks;
#[path = "common/world.rs"]
mod world;
#[path = "common/world_ops.rs"]
mod world_ops;

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use common::{BRANCH, TestError, git, posix};
use hooks::write_hook;
use loom::state_sync::{
    BoxFuture, Clock, FlushOutcome, StateSync, SyncConfig, SyncError, SystemClock,
};
use loom_core::state::{Actor, Cause, EpicState, ItemKind, ItemRef, StoryState};
use loom_plan::{Severity, check, read};
use loom_store::state::{MoveRequest, StateStore, Target};
use loom_store::testing::TestDb;
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;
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
        ManualClock::new(now_in_seconds(), false),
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

// AC: TU-02.3
#[tokio::test]
async fn no_state_at_all_is_unchanged() -> TestResult {
    let f = fixture().await?;
    let head = f.world.head()?;

    let outcome = f.sync.flush().await?;

    assert_eq!(outcome, FlushOutcome::Unchanged);
    assert_eq!(f.world.head()?, head);
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn the_last_item_leaving_the_repo_empties_state_then_stays_unchanged() -> TestResult {
    let f = fixture().await?;
    two_moves(&f.store).await?;
    f.sync.flush().await?;
    assert!(f.world.show(STATE_FILE).is_ok());

    let story = "components/web/initiative-shop/tickets/epic-cart";
    f.world.jann_pushes(&[
        (&format!("{story}/epic-cart.md"), None),
        (&format!("{story}/tickets/story-add.md"), None),
        (&format!("{story}/tickets/story-clear.md"), None),
        (&format!("{story}/tickets/story-remove.md"), None),
    ])?;
    let emptied = f.sync.flush().await?;
    assert!(
        matches!(emptied, FlushOutcome::Committed { .. }),
        "{emptied:?}"
    );
    assert!(f.world.show(STATE_FILE).is_err());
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
        ManualClock::new(now_in_seconds(), false),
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

/// The guarded value, also of a poisoned lock (a failed test must not hide its own error).
fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A clock moved by hand: `sleep(d)` logs `d`, waits for a permit when `gated`, then moves `now`
/// by `d`. Without the gate a sleep returns at once.
struct ManualClock {
    now: Mutex<SystemTime>,
    sleeps: Mutex<Vec<Duration>>,
    gate: Option<Semaphore>,
}

impl ManualClock {
    fn new(now: SystemTime, gated: bool) -> Arc<Self> {
        Arc::new(Self {
            now: Mutex::new(now),
            sleeps: Mutex::new(Vec::new()),
            gate: gated.then(|| Semaphore::new(0)),
        })
    }

    fn sleeps(&self) -> Vec<Duration> {
        locked(&self.sleeps).clone()
    }

    /// Lets one gated sleep end.
    fn release(&self) {
        if let Some(gate) = &self.gate {
            gate.add_permits(1);
        }
    }
}

impl Clock for ManualClock {
    fn now(&self) -> SystemTime {
        *locked(&self.now)
    }

    fn sleep(&self, d: Duration) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            locked(&self.sleeps).push(d);
            if let Some(gate) = &self.gate
                && let Ok(permit) = gate.acquire().await
            {
                permit.forget();
            }
            *locked(&self.now) += d;
        })
    }
}

/// Whole seconds, so that `%at` reads back exactly.
fn now_in_seconds() -> SystemTime {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    UNIX_EPOCH + Duration::from_secs(seconds)
}

/// Polls `check` every 50 ms for up to 20 s.
async fn wait_for(what: &str, mut check: impl FnMut() -> Result<bool, TestError>) -> TestResult {
    for _ in 0..400 {
        if check()? {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err(format!("timed out waiting for {what}").into())
}

/// How many commits after `base` on the remote touch `_state/`.
fn state_commits(world: &World, base: &str) -> Result<usize, TestError> {
    let range = format!("{base}..{BRANCH}");
    let n = git(
        &world.remote,
        &["rev-list", "--count", &range, "--", "_state"],
    )?;
    Ok(n.parse()?)
}

type RunHandle = tokio::task::JoinHandle<Result<(), SyncError>>;

fn start(sync: StateSync, token: &CancellationToken) -> RunHandle {
    tokio::spawn(sync.run(token.clone()))
}

async fn stop(token: &CancellationToken, handle: RunHandle) -> TestResult {
    token.cancel();
    handle.await??;
    Ok(())
}

fn sync_with(f: &Fixture, clock: Arc<dyn Clock>) -> StateSync {
    StateSync::new(f.store.clone(), config(&f.world, PROJECT), clock)
}

fn story(key: &str) -> ItemRef {
    item(ItemKind::Story, key, Some("SH-1"))
}

/// Ten legal moves on top of `two_moves`.
async fn ten_moves(state: &StateStore) -> TestResult {
    let steps: [(&str, StoryState); 10] = [
        ("SH-3", StoryState::Queued),
        ("SH-4", StoryState::Queued),
        ("SH-2", StoryState::Refining),
        ("SH-3", StoryState::Refining),
        ("SH-4", StoryState::Refining),
        ("SH-2", StoryState::Refined),
        ("SH-3", StoryState::Refined),
        ("SH-2", StoryState::Implementing),
        ("SH-3", StoryState::Implementing),
        ("SH-2", StoryState::InReview),
    ];
    for (n, (key, to)) in steps.into_iter().enumerate() {
        state
            .apply(&mv(story(key), Target::Story(to), &format!("ten-{n}")))
            .await?;
    }
    Ok(())
}

fn author_time(world: &World) -> Result<u64, TestError> {
    Ok(git(&world.remote, &["log", "-1", "--format=%at", BRANCH])?.parse()?)
}

// AC: TU-02.3
#[tokio::test]
async fn many_moves_one_commit() -> TestResult {
    let f = fixture().await?;
    let base = f.world.head()?;
    two_moves(&f.store).await?;
    let clock = ManualClock::new(now_in_seconds(), true);
    sync_with(&f, clock.clone()).flush().await?;
    assert_eq!(state_commits(&f.world, &base)?, 1);
    // The start flush finds a commit from this very second and waits a minute on the clock;
    // all ten moves land while it waits.
    let token = CancellationToken::new();
    let handle = start(sync_with(&f, clock.clone()), &token);
    wait_for("the start flush to wait", || Ok(clock.sleeps().len() == 1)).await?;
    ten_moves(&f.store).await?;
    clock.release();

    wait_for("the batch commit", || {
        Ok(state_commits(&f.world, &base)? == 2)
    })
    .await?;
    let first = author_time(&f.world)?;
    let text = f.world.show(STATE_FILE)?;
    assert!(text.contains("SH-3") && text.contains("SH-4"), "{text}");
    assert!(text.contains("in-review"), "{text}");

    // The notifications of the ten moves start further flushes; each waits again. One more
    // move lands while one waits.
    wait_for("the next flush to wait", || Ok(clock.sleeps().len() >= 2)).await?;
    f.store
        .apply(&mv(
            story("SH-4"),
            Target::Story(StoryState::Refined),
            "late",
        ))
        .await?;
    clock.release();
    wait_for("the second commit", || {
        Ok(state_commits(&f.world, &base)? == 3)
    })
    .await?;
    let second = author_time(&f.world)?;
    assert!(second >= first + 60, "{first} then {second}");

    stop(&token, handle).await?;
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn restart_waits_out_the_last_commit() -> TestResult {
    let f = fixture().await?;
    let base = f.world.head()?;
    let now = now_in_seconds();
    let thirty_ago = now.duration_since(UNIX_EPOCH)?.as_secs() - 30;
    // A state change dated 30 s before the clock's now is already on the remote.
    let stray = f.world.jann.join("_state/web");
    fs::create_dir_all(&stray)?;
    fs::write(stray.join("stray.toml"), "# stray\n")?;
    git(&f.world.jann, &["add", "-A"])?;
    let date = format!("@{thirty_ago} +0000");
    git(
        &f.world.jann,
        &["commit", "-q", "-m", "state", "--date", &date],
    )?;
    git(
        &f.world.jann,
        &["push", "-q", "origin", &format!("HEAD:{BRANCH}")],
    )?;

    let clock = ManualClock::new(now, false);
    let token = CancellationToken::new();
    let handle = start(sync_with(&f, clock.clone()), &token);
    wait_for("the commit", || Ok(state_commits(&f.world, &base)? == 2)).await?;

    assert_eq!(clock.sleeps().first(), Some(&Duration::from_secs(30)));
    assert_eq!(author_time(&f.world)?, thirty_ago + 60);
    stop(&token, handle).await?;
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn move_from_another_pool_wakes_the_sync() -> TestResult {
    let f = fixture().await?;
    let base = f.world.head()?;
    let token = CancellationToken::new();
    let clock = ManualClock::new(now_in_seconds(), false);
    let handle = start(sync_with(&f, clock), &token);

    let options = (*f.db.pool().connect_options()).clone();
    let other = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await?;
    let other_store = StateStore::new(other.clone());
    // The epic first: once its commit is on the remote, the start flush is over, so the story's
    // commit below can only come from the notification of the other pool's move.
    let epic = item(ItemKind::Epic, "SH-1", None);
    other_store
        .apply(&mv(epic, Target::Epic(EpicState::Intake), "a"))
        .await?;
    wait_for("the epic's commit", || {
        Ok(state_commits(&f.world, &base)? >= 1)
    })
    .await?;
    let commits = state_commits(&f.world, &base)?;
    let child = item(ItemKind::Story, "SH-2", Some("SH-1"));
    other_store
        .apply(&mv(child, Target::Story(StoryState::Queued), "c"))
        .await?;

    wait_for("the story's commit", || {
        Ok(state_commits(&f.world, &base)? == commits + 1)
    })
    .await?;
    assert!(f.world.show(STATE_FILE)?.contains("SH-2"));
    stop(&token, handle).await?;
    other.close().await;
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn stale_index_lock_is_removed() -> TestResult {
    let f = fixture().await?;
    let base = f.world.head()?;
    two_moves(&f.store).await?;
    fs::write(f.world.sync.join(".git/index.lock"), "")?;
    let clock = ManualClock::new(now_in_seconds(), false);
    let token = CancellationToken::new();
    let handle = start(sync_with(&f, clock), &token);

    wait_for("the start flush", || {
        Ok(state_commits(&f.world, &base)? == 1)
    })
    .await?;
    stop(&token, handle).await?;
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn stale_ref_locks_are_removed() -> TestResult {
    let f = fixture().await?;
    let base = f.world.head()?;
    two_moves(&f.store).await?;
    let git_dir = f.world.sync.join(".git");
    fs::write(git_dir.join("HEAD.lock"), "")?;
    fs::write(git_dir.join(format!("refs/heads/{BRANCH}.lock")), "")?;
    fs::write(git_dir.join("packed-refs.lock"), "")?;
    let clock = ManualClock::new(now_in_seconds(), false);
    let token = CancellationToken::new();
    let handle = start(sync_with(&f, clock), &token);

    wait_for("the start flush", || {
        Ok(state_commits(&f.world, &base)? == 1)
    })
    .await?;
    stop(&token, handle).await?;
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn stale_locks_are_removed_before_a_retry() -> TestResult {
    let f = fixture().await?;
    let base = f.world.head()?;
    two_moves(&f.store).await?;
    let away = f.world.remote.with_extension("away");
    fs::rename(&f.world.remote, &away)?;
    let clock = ManualClock::new(now_in_seconds(), true);
    let token = CancellationToken::new();
    let handle = start(sync_with(&f, clock.clone()), &token);

    wait_for("the retry wait", || Ok(clock.sleeps().len() == 1)).await?;
    // A killed git left locks behind during the failed flush.
    let git_dir = f.world.sync.join(".git");
    fs::write(git_dir.join("HEAD.lock"), "")?;
    fs::write(git_dir.join(format!("refs/heads/{BRANCH}.lock")), "")?;
    fs::rename(&away, &f.world.remote)?;
    clock.release();

    wait_for("the retry commit", || {
        Ok(state_commits(&f.world, &base)? == 1)
    })
    .await?;
    stop(&token, handle).await?;
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn a_lock_that_cannot_be_removed_before_a_retry_does_not_end_run() -> TestResult {
    let f = fixture().await?;
    let base = f.world.head()?;
    two_moves(&f.store).await?;
    let away = f.world.remote.with_extension("away");
    fs::rename(&f.world.remote, &away)?;
    let clock = ManualClock::new(now_in_seconds(), true);
    let token = CancellationToken::new();
    let handle = start(sync_with(&f, clock.clone()), &token);

    wait_for("the retry wait", || Ok(clock.sleeps().len() == 1)).await?;
    // A directory, not a file: removing it as a file fails.
    let bad = f.world.sync.join(".git/refs/heads/x.lock");
    fs::create_dir(&bad)?;
    fs::rename(&away, &f.world.remote)?;
    clock.release();

    // The attempt fails without a flush; the sync waits another interval and keeps running.
    wait_for("the second retry wait", || Ok(clock.sleeps().len() == 2)).await?;
    assert!(!handle.is_finished());
    assert_eq!(state_commits(&f.world, &base)?, 0);

    fs::remove_dir(&bad)?;
    clock.release();
    wait_for("the retry commit", || {
        Ok(state_commits(&f.world, &base)? == 1)
    })
    .await?;
    stop(&token, handle).await?;
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn shutdown_ends_run() -> TestResult {
    let f = fixture().await?;
    let token = CancellationToken::new();
    let handle = start(sync_with(&f, Arc::new(SystemClock)), &token);
    tokio::time::sleep(Duration::from_millis(500)).await;
    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), handle).await;
    assert!(matches!(result, Ok(Ok(Ok(())))), "{result:?}");
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn failed_flush_is_retried_after_the_interval() -> TestResult {
    let f = fixture().await?;
    let base = f.world.head()?;
    two_moves(&f.store).await?;
    let away = f.world.remote.with_extension("away");
    fs::rename(&f.world.remote, &away)?;
    let clock = ManualClock::new(now_in_seconds(), true);
    let token = CancellationToken::new();
    let handle = start(sync_with(&f, clock.clone()), &token);

    // The start flush fails (no remote); the sync waits an interval for its retry.
    wait_for("the retry wait", || Ok(clock.sleeps().len() == 1)).await?;
    assert_eq!(clock.sleeps(), [Duration::from_secs(60)]);
    fs::rename(&away, &f.world.remote)?;
    clock.release();

    wait_for("the retry commit", || {
        Ok(state_commits(&f.world, &base)? == 1)
    })
    .await?;
    stop(&token, handle).await?;
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn shutdown_interrupts_a_waiting_flush() -> TestResult {
    let f = fixture().await?;
    two_moves(&f.store).await?;
    let clock = ManualClock::new(now_in_seconds(), true);
    sync_with(&f, clock.clone()).flush().await?;
    let token = CancellationToken::new();
    let handle = start(sync_with(&f, clock.clone()), &token);
    wait_for("the start flush to wait", || Ok(clock.sleeps().len() == 1)).await?;

    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), handle).await;
    assert!(matches!(result, Ok(Ok(Ok(())))), "{result:?}");
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn a_push_that_fails_for_another_reason_is_a_git_error() -> TestResult {
    let f = fixture().await?;
    two_moves(&f.store).await?;
    // Fetching works, pushing goes nowhere: not a rejection, so no new attempt.
    let nowhere = f.world.remote.with_extension("nowhere");
    git(
        &f.world.sync,
        &["config", "remote.origin.pushurl", &posix(&nowhere)],
    )?;
    let outcome = f.sync.flush().await;
    assert!(matches!(outcome, Err(SyncError::Git(_))), "{outcome:?}");
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn a_file_named_state_is_an_io_error() -> TestResult {
    let f = fixture().await?;
    two_moves(&f.store).await?;
    f.world
        .jann_pushes(&[("_state", Some("not a directory"))])?;
    let head = f.world.head()?;
    let outcome = f.sync.flush().await;
    assert!(matches!(outcome, Err(SyncError::Io(_))), "{outcome:?}");
    assert_eq!(f.world.head()?, head);
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn an_index_lock_that_cannot_be_removed_ends_run() -> TestResult {
    let f = fixture().await?;
    // A directory, not a file: removing it as a file fails.
    fs::create_dir(f.world.sync.join(".git/index.lock"))?;
    let token = CancellationToken::new();
    let clock = ManualClock::new(now_in_seconds(), false);
    let result = start(sync_with(&f, clock), &token).await?;
    assert!(matches!(result, Err(SyncError::Io(_))), "{result:?}");
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn moves_of_other_projects_are_ignored() -> TestResult {
    let f = fixture().await?;
    let base = f.world.head()?;
    two_moves(&f.store).await?;
    let token = CancellationToken::new();
    let clock = ManualClock::new(now_in_seconds(), false);
    let handle = start(sync_with(&f, clock), &token);
    wait_for("the start flush", || {
        Ok(state_commits(&f.world, &base)? == 1)
    })
    .await?;

    let mut elsewhere = mv(
        item(ItemKind::Story, "XX-1", None),
        Target::Story(StoryState::Queued),
        "x",
    );
    elsewhere.item.project = "other".into();
    f.store.apply(&elsewhere).await?;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(state_commits(&f.world, &base)?, 1);

    // A move of the sync's project still wakes it.
    f.store
        .apply(&mv(
            item(ItemKind::Story, "SH-3", Some("SH-1")),
            Target::Story(StoryState::Queued),
            "y",
        ))
        .await?;
    wait_for("the second commit", || {
        Ok(state_commits(&f.world, &base)? == 2)
    })
    .await?;
    stop(&token, handle).await?;
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn a_closed_pool_ends_run_cleanly() -> TestResult {
    let f = fixture().await?;
    let token = CancellationToken::new();
    let clock = ManualClock::new(now_in_seconds(), false);
    let handle = start(sync_with(&f, clock), &token);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let pool = f.db.pool().clone();
    let closing = tokio::spawn(async move { pool.close().await });
    let result = tokio::time::timeout(Duration::from_secs(10), handle).await;
    assert!(matches!(result, Ok(Ok(Ok(())))), "{result:?}");
    closing.await?;
    f.db.drop_db().await?;
    Ok(())
}

/// Lets the throwaway database accept connections or not (set from the server's own database,
/// as PostgreSQL does not allow it from the database itself).
async fn allow_connections(db: &TestDb, allow: bool) -> TestResult {
    let options = (*db.pool().connect_options()).clone().database("postgres");
    let mut admin = PgConnection::connect_with(&options).await?;
    sqlx::query(&format!(
        "alter database {} allow_connections {allow}",
        db.name()
    ))
    .execute(&mut admin)
    .await?;
    admin.close().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn a_listener_that_cannot_reconnect_is_retried_after_the_interval() -> TestResult {
    let f = fixture().await?;
    let base = f.world.head()?;
    two_moves(&f.store).await?;
    // The sync has a pool of its own, so that the test can cut it off from the database.
    let options = (*f.db.pool().connect_options()).clone();
    let own = PgPoolOptions::new()
        .max_connections(3)
        .acquire_timeout(Duration::from_secs(2))
        .connect_with(options)
        .await?;
    let clock = ManualClock::new(now_in_seconds(), true);
    let sync = StateSync::new(
        StateStore::new(own.clone()),
        config(&f.world, PROJECT),
        clock.clone(),
    );
    let token = CancellationToken::new();
    let handle = start(sync, &token);
    wait_for("the start flush", || {
        Ok(state_commits(&f.world, &base)? == 1)
    })
    .await?;

    // No new connections, and the ones of the sync are gone: the listener loses its
    // connection, and cannot get another one.
    allow_connections(&f.db, false).await?;
    sqlx::query(
        "select count(pg_terminate_backend(pid)) from pg_stat_activity \
         where datname = current_database() and pid <> pg_backend_pid()",
    )
    .fetch_one(f.db.pool())
    .await?;
    // The flush after the lost connection waits out the interval first, fails at the store, and
    // is retried after one interval; the listener, which cannot reconnect, waits one as well.
    wait_for("the flush to wait", || Ok(!clock.sleeps().is_empty())).await?;
    clock.release();
    wait_for("the retry waits", || Ok(clock.sleeps().len() >= 3)).await?;
    assert!(clock.sleeps().iter().all(|d| *d == Duration::from_secs(60)));

    token.cancel();
    let result = tokio::time::timeout(Duration::from_secs(5), handle).await;
    assert!(matches!(result, Ok(Ok(Ok(())))), "{result:?}");
    allow_connections(&f.db, true).await?;
    own.close().await;
    f.db.drop_db().await?;
    Ok(())
}

// AC: TU-02.3
#[tokio::test]
async fn tags_named_as_the_branch_do_not_disturb_the_sync() -> TestResult {
    let f = fixture().await?;
    let old = f.world.head()?;
    for tag in [BRANCH.to_owned(), format!("origin/{BRANCH}")] {
        git(&f.world.jann, &["tag", &tag, &old])?;
        let whole = format!("refs/tags/{tag}");
        git(&f.world.jann, &["push", "-q", "origin", &whole])?;
    }
    let later = "docs/later.md";
    git(&f.world.jann, &["checkout", "-q", "--detach"])?;
    std::fs::create_dir_all(f.world.jann.join("docs"))?;
    std::fs::write(f.world.jann.join(later), "later\n")?;
    git(&f.world.jann, &["add", "-A"])?;
    git(&f.world.jann, &["commit", "-q", "-m", "docs: later"])?;
    let to = format!("HEAD:refs/heads/{BRANCH}");
    git(&f.world.jann, &["push", "-q", "origin", &to])?;
    two_moves(&f.store).await?;

    let flushed = f.sync.flush().await?;

    assert!(
        matches!(flushed, FlushOutcome::Committed { .. }),
        "{flushed:?}"
    );
    let branch = format!("refs/heads/{BRANCH}");
    let shown = git(&f.world.remote, &["show", &format!("{branch}:{later}")])?;
    assert_eq!(shown, "later");
    f.db.drop_db().await?;
    Ok(())
}
