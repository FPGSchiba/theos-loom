//! The driver of the scripted run: it applies every step from the first (spec P02 §5.7).
//!
//! It keeps no progress of its own: a restarted driver starts at step 1 again, moves already
//! stored return their stored event (R-e), and flushes render the store anew (D4). The database
//! and git are its whole state (T6).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use loom::state_sync::{StateSync, SyncConfig, SystemClock};
use loom_store::state::StateStore;
use sqlx::PgPool;

use crate::common::BRANCH;
use crate::git;
use crate::script::{self, JANN_FILE, JANN_TEXT, PROJECT, Step};

/// Verifies the store, then runs every step of the script on `pool`, the sync's `clone` and
/// Jann's clone `jann`.
///
/// The sync waits no interval and flushes only at the script's `Flush` steps, so every run hits
/// the crash points in the same order.
pub async fn run(pool: &PgPool, clone: &Path, jann: &Path) -> anyhow::Result<()> {
    let store = StateStore::new(pool.clone());
    store.verify().await.context("verify at the start")?;
    let sync = StateSync::new(
        store.clone(),
        SyncConfig {
            project: PROJECT.into(),
            clone: clone.to_owned(),
            remote: "origin".into(),
            branch: BRANCH.into(),
            interval: Duration::ZERO,
        },
        Arc::new(SystemClock),
    );
    for (i, step) in script::steps().iter().enumerate() {
        let n = i + 1;
        match step {
            Step::Move(request) => {
                store
                    .apply(request)
                    .await
                    .with_context(|| format!("step {n}: {request:?}"))?;
            }
            Step::Flush => {
                sync.flush()
                    .await
                    .with_context(|| format!("step {n}: flush"))?;
            }
            Step::JannCommit => {
                jann_commit(jann).with_context(|| format!("step {n}: Jann's commit"))?;
            }
        }
    }
    Ok(())
}

/// Jann commits his file and pushes, unless the remote already holds it byte for byte.
fn jann_commit(jann: &Path) -> anyhow::Result<()> {
    git::text(jann, &["pull", "-q", "--ff-only", "origin", BRANCH])?;
    let spec = format!("HEAD:{JANN_FILE}");
    if git::bytes(jann, &["cat-file", "blob", &spec]).is_ok_and(|b| b == JANN_TEXT.as_bytes()) {
        return Ok(());
    }
    std::fs::write(jann.join(JANN_FILE), JANN_TEXT)?;
    git::text(jann, &["add", "--", JANN_FILE])?;
    git::text(jann, &["commit", "-q", "-m", "docs: Jann's note"])?;
    git::text(jann, &["push", "-q", "origin", &format!("HEAD:{BRANCH}")])?;
    Ok(())
}
