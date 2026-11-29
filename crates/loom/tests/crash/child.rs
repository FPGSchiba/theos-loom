//! The child role of the crash test: the test binary run again, selected by the environment.
//!
//! The parent starts the test `crash_child` of this binary with `LOOM_CRASH_ROLE` set; without the
//! variable the test returns at once. The child connects to the parent's throwaway database by
//! name (it never creates or drops one) and runs the driver on the parent's clones.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Context, anyhow, bail};
use fail::FailScenario;
use loom::state_sync::CRASH_POINTS as SYNC_POINTS;
use loom_store::state::CRASH_POINTS as STORE_POINTS;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use tokio::process::Command;

use crate::driver;

const ROLE: &str = "LOOM_CRASH_ROLE";
const AT: &str = "LOOM_CRASH_AT";
const DATABASE: &str = "LOOM_CRASH_DATABASE";
const CLONE: &str = "LOOM_CRASH_CLONE";
const JANN: &str = "LOOM_CRASH_JANN";
/// The server's URL; the child inherits it from the parent.
const SERVER: &str = "LOOM_TEST_DATABASE_URL";
/// The prefix of the line the counting child prints per crash point hit.
const HIT: &str = "HIT ";
/// The prefix of the line the aborting child prints just before it aborts.
const ABORT: &str = "ABORT ";
/// How long one child may run before the parent kills it.
const CHILD_LIMIT: Duration = Duration::from_secs(300);

/// What a child does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Runs the script and prints one [`HIT`] line per crash point hit.
    Count,
    /// Runs the script and aborts the process at the given hit (from 1).
    Abort(usize),
    /// Runs the script without crash points: the restart.
    Plain,
}

/// Where a child works: the parent's database and clones.
pub struct Place<'a> {
    /// The name of the throwaway database.
    pub database: &'a str,
    /// The sync's clone.
    pub clone: &'a Path,
    /// Jann's clone.
    pub jann: &'a Path,
}

/// Runs this test binary as a child in `role` on `place` and waits for it.
pub async fn spawn(role: Role, place: &Place<'_>) -> anyhow::Result<Output> {
    let (name, at) = match role {
        Role::Count => ("count", 0),
        Role::Abort(n) => ("abort", n),
        Role::Plain => ("plain", 0),
    };
    let child = Command::new(std::env::current_exe()?)
        .args(["crash_child", "--exact", "--nocapture"])
        .env(ROLE, name)
        .env(AT, at.to_string())
        .env(DATABASE, place.database)
        .env(CLONE, place.clone)
        .env(JANN, place.jann)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    tokio::time::timeout(CHILD_LIMIT, child.wait_with_output())
        .await
        .map_err(|_| anyhow!("the {name} child ran longer than {CHILD_LIMIT:?}"))?
        .map_err(Into::into)
}

/// The rest of every line of the child's stdout that starts with `prefix`, in order.
fn lines(output: &Output, prefix: &str) -> Vec<String> {
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix(prefix))
        .map(str::to_owned)
        .collect()
}

/// The crash point names a counting child printed, in order.
pub fn hits(output: &Output) -> Vec<String> {
    lines(output, HIT)
}

/// The crash point names an aborting child said it died at (one, when it aborted as told).
pub fn aborted_at(output: &Output) -> Vec<String> {
    lines(output, ABORT)
}

/// Writes `<prefix><name>` to stdout and flushes it. The child's stdout is the protocol with the
/// parent; a lost line would make the test wrong, so the child dies instead.
fn say(prefix: &str, name: &str) {
    let mut out = std::io::stdout().lock();
    if writeln!(out, "{prefix}{name}")
        .and_then(|()| out.flush())
        .is_err()
    {
        std::process::abort();
    }
}

/// The role in the environment; `None` when this process is not a child.
fn role() -> anyhow::Result<Option<Role>> {
    let Ok(name) = std::env::var(ROLE) else {
        return Ok(None);
    };
    Ok(Some(match name.as_str() {
        "count" => Role::Count,
        "abort" => Role::Abort(std::env::var(AT)?.parse()?),
        "plain" => Role::Plain,
        other => bail!("unknown {ROLE} {other:?}"),
    }))
}

/// One callback on every crash point, counting hits over all points in one sequence.
fn set_callbacks(role: Role) -> anyhow::Result<()> {
    let count = Arc::new(AtomicUsize::new(0));
    for name in STORE_POINTS.iter().chain(SYNC_POINTS) {
        let count = Arc::clone(&count);
        fail::cfg_callback(*name, move || {
            let n = count.fetch_add(1, Ordering::SeqCst) + 1;
            match role {
                Role::Count => say(HIT, name),
                Role::Abort(at) if n == at => {
                    say(ABORT, name);
                    std::process::abort();
                }
                Role::Abort(_) | Role::Plain => {}
            }
        })
        .map_err(|e| anyhow!("cannot configure {name}: {e}"))?;
    }
    Ok(())
}

/// The child's work; returns at once when this process is not a child.
pub async fn main() -> anyhow::Result<()> {
    let Some(role) = role()? else {
        return Ok(());
    };
    let scenario = FailScenario::setup();
    if role != Role::Plain {
        set_callbacks(role)?;
    }
    let options =
        PgConnectOptions::from_str(&std::env::var(SERVER)?)?.database(&std::env::var(DATABASE)?);
    let pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with(options)
        .await?;
    let clone = PathBuf::from(std::env::var(CLONE)?);
    let jann = PathBuf::from(std::env::var(JANN)?);
    let result = driver::run(&pool, &clone, &jann)
        .await
        .with_context(|| format!("the {role:?} child failed"));
    pool.close().await;
    scenario.teardown();
    result
}
