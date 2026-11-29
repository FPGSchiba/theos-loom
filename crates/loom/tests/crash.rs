//! The crash test (TU-02.4, spec P02 §5.7): after a kill at any crash point, a restarted Loom
//! reaches the same state as one that was not killed.
//!
//! The children are this binary run again (`crash/child.rs`). The registry of `fail` is global to
//! a process, so the crash points live in a binary of their own, and only the children set them.

#[path = "crash/child.rs"]
mod child;
mod common;
#[path = "crash/compare.rs"]
mod compare;
#[path = "crash/driver.rs"]
mod driver;
#[path = "crash/git.rs"]
mod git;
#[path = "crash/script.rs"]
mod script;
#[path = "common/world.rs"]
mod world;

use std::process::Output;
use std::sync::Arc;

use anyhow::{anyhow, bail, ensure};
use child::{Place, Role};
use compare::State;
use loom_store::state::StateStore;
use loom_store::testing::TestDb;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use world::World;

/// The entry point of a child; returns at once in a normal test run.
#[tokio::test]
async fn crash_child() -> anyhow::Result<()> {
    child::main().await
}

/// The connections of the parent's pool per database: it reads one query at a time.
const POOL_SIZE: u32 = 2;

/// A fresh database and planning repo for one run.
struct Fresh {
    db: TestDb,
    world: World,
}

impl Fresh {
    async fn new() -> anyhow::Result<Fresh> {
        // The repo first: a failure there leaves no database behind.
        let world = World::new().map_err(|e| anyhow!("{e}"))?;
        let db = TestDb::create_with_pool_size(POOL_SIZE).await?;
        Ok(Fresh { db, world })
    }

    async fn spawn(&self, role: Role) -> anyhow::Result<Output> {
        let place = Place {
            database: self.db.name(),
            clone: &self.world.sync,
            jann: &self.world.jann,
        };
        child::spawn(role, &place).await
    }

    async fn state(&self) -> anyhow::Result<State> {
        State::read(&StateStore::new(self.db.pool().clone()), &self.world.remote).await
    }

    /// Drops the database whatever `result` is, then returns `result`.
    async fn finish<T>(self, result: anyhow::Result<T>) -> anyhow::Result<T> {
        let dropped = self.db.drop_db().await;
        let value = result?;
        dropped?;
        Ok(value)
    }
}

/// What a child printed, for a failure message.
fn describe(output: &Output) -> String {
    format!(
        "status {:?}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The reference: the script run once with counting crash points; its hits and end state.
async fn reference() -> anyhow::Result<(Vec<String>, State)> {
    let fresh = Fresh::new().await?;
    let result = count(&fresh).await;
    fresh.finish(result).await
}

async fn count(fresh: &Fresh) -> anyhow::Result<(Vec<String>, State)> {
    let output = fresh.spawn(Role::Count).await?;
    ensure!(
        output.status.success(),
        "the reference failed: {}",
        describe(&output)
    );
    Ok((child::hits(&output), fresh.state().await?))
}

/// Whether the child died by `abort()`: SIGABRT on unix; on Windows std's `abort` is
/// `__fastfail`, which ends the process with `STATUS_STACK_BUFFER_OVERRUN` (0xC0000409).
fn aborted(output: &Output) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        output.status.signal() == Some(6)
    }
    #[cfg(windows)]
    {
        output.status.code().map(i32::cast_unsigned) == Some(0xC000_0409)
    }
}

/// One case: kill at hit `n`, restart, compare with the reference.
async fn case(n: usize, hit: Hit, expected: Arc<State>) -> anyhow::Result<()> {
    let fresh = Fresh::new().await?;
    let result = kill_and_restart(&fresh, n, &hit, &expected).await;
    fresh.finish(result).await
}

/// Kills a child at hit `n`, restarts it, and compares the end with `expected`.
async fn kill_and_restart(
    fresh: &Fresh,
    n: usize,
    hit: &Hit,
    expected: &State,
) -> anyhow::Result<()> {
    let point = &hit.label;
    let killed = fresh.spawn(Role::Abort(n)).await?;
    ensure!(
        aborted(&killed),
        "hit {n} ({point}): the child was not killed: {}",
        describe(&killed)
    );
    ensure!(
        child::aborted_at(&killed) == [hit.name.as_str()],
        "hit {n} ({point}): the child died elsewhere: {}",
        describe(&killed)
    );
    let restart = fresh.spawn(Role::Plain).await?;
    ensure!(
        restart.status.success(),
        "hit {n} ({point}): the restart failed: {}",
        describe(&restart)
    );
    let got = fresh.state().await?;
    ensure!(
        got == *expected,
        "hit {n} ({point}): the restart ended unlike the reference:\n{}",
        expected.diff(&got)
    );
    Ok(())
}

/// One crash point hit of the reference.
struct Hit {
    /// The crash point.
    name: String,
    /// `name#occurrence`, as the spec names a hit.
    label: String,
}

/// Every hit of the reference, with its label.
fn named(hits: &[String]) -> Vec<Hit> {
    let mut seen = std::collections::BTreeMap::<&str, usize>::new();
    hits.iter()
        .map(|h| {
            let k = seen.entry(h).or_default();
            *k += 1;
            Hit {
                name: h.clone(),
                label: format!("{h}#{k}"),
            }
        })
        .collect()
}

// AC: TU-02.4
#[tokio::test(flavor = "multi_thread")]
async fn killed_at_every_point_ends_like_the_reference() -> anyhow::Result<()> {
    let (first, second) = tokio::join!(reference(), reference());
    let ((hits, expected), (again, other)) = (first?, second?);
    ensure!(hits == again, "the hits differ between two reference runs");
    ensure!(
        expected == other,
        "two reference runs ended differently:\n{}",
        expected.diff(&other)
    );
    ensure!(
        expected.loom_commit_paths.iter().eq(["_state"]),
        "Loom committed outside _state/: {:?}",
        expected.loom_commit_paths
    );
    ensure!(
        expected.jann_file.as_deref() == Some(script::JANN_TEXT),
        "Jann's file is not his: {:?}",
        expected.jann_file
    );
    for point in loom_store::state::CRASH_POINTS
        .iter()
        .chain(loom::state_sync::CRASH_POINTS)
    {
        ensure!(hits.iter().any(|h| h == point), "{point} was never hit");
    }

    let expected = Arc::new(expected);
    let parallel = std::thread::available_parallelism().map_or(4, |n| n.get().min(16));
    let limit = Arc::new(Semaphore::new(parallel));
    let mut cases = JoinSet::new();
    for (i, hit) in named(&hits).into_iter().enumerate() {
        let (limit, expected) = (Arc::clone(&limit), Arc::clone(&expected));
        cases.spawn(async move {
            let _permit = limit.acquire_owned().await?;
            case(i + 1, hit, expected).await
        });
    }
    // Every case runs to its end (and drops its database), whatever the others do.
    let mut failures = Vec::new();
    let mut done = 0;
    while let Some(joined) = cases.join_next().await {
        done += 1;
        match joined {
            Ok(Ok(())) => {}
            Ok(Err(e)) => failures.push(format!("{e:#}")),
            Err(e) => failures.push(format!("a case did not finish: {e}")),
        }
    }
    ensure!(done == hits.len(), "{done} cases for {} hits", hits.len());
    if !failures.is_empty() {
        bail!(
            "{} of {} kills did not end like the reference:\n\n{}",
            failures.len(),
            hits.len(),
            failures.join("\n\n")
        );
    }
    Ok(())
}
