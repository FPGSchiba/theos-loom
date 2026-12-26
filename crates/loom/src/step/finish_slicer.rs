//! `finish` of a slicer (R-o, spec §10.4): from the run's capture in Loom's inspection repository of
//! the planning repo, keys the new stories, checks the planning repo, commits the keys, pushes the
//! slicing branch with the planning token and opens the pull request.
//!
//! Nothing of the worker's clone is read. In this order:
//! 1. the run's snapshot is exported into a scratch folder of Loom's (P06's `export_tree`, which
//!    refuses escaping paths and is capped, H5);
//! 2. `keys::assign` and `loom plan check` run there; errors block the epic;
//! 3. what the keys changed in the epic's `tickets/` folder is committed in the inspection
//!    repository on top of the run's head (H11: blobs written without filters, an index read from
//!    head; every other entry stays head's), under Loom's identity with the `Loom-Run` trailer;
//! 4. that commit (or head, when the keys changed nothing) is pushed, checked first against the
//!    run's base: only the epic's `tickets/` may differ, the range has no merge commit (H4).
//!    Anything else blocks the epic with the paths named.

use std::fmt::Write as _;
use std::path::Path;

use loom_core::state::ItemRef;
use loom_gate::GateError;
use loom_gate::repo::Checkout;
use loom_plan::Severity;
use loom_store::runs::RunRow;

use super::{StepDeps, StepError, block};
use crate::driver::Captured;
use crate::inspect::{FolderCommit, InspectError, PushLimits, PushPaths};
use crate::verdict::export_caps;

/// Opens the slicing pull request for the slicer run `row` of `epic`.
pub(super) async fn run(deps: &StepDeps, epic: &ItemRef, row: &RunRow) -> Result<(), StepError> {
    let Some(captured) = deps.driver.captured(row.id) else {
        // The capture went with a restart: Loom's own interruption, not a failure (R-e).
        tracing::warn!(run = %row.id, "the slicer's capture is gone; the run is interrupted");
        return Ok(deps.stores.runs.interrupt(row.id).await?);
    };
    let folder = row
        .inputs
        .brief
        .epic
        .clone()
        .ok_or_else(|| StepError::Run {
            run: row.id,
            reason: "its brief names no epic".to_owned(),
        })?;
    let tickets = format!("{}/tickets", folder.trim_end_matches('/'));
    let export = tempfile::tempdir().map_err(StepError::io("cannot make a scratch folder"))?;
    if let Some(why) = exported(&captured, export.path()).await? {
        let note = format!("the slicing (run {}) cannot be read: {why}", row.id);
        return refuse(deps, epic, row, &note).await;
    }
    if let Err(why) = keyed_and_clean(export.path(), &folder).await? {
        let note = format!(
            "the slicing (run {}) leaves the planning repo with errors in `loom plan check`: {why}",
            row.id
        );
        return refuse(deps, epic, row, &note).await;
    }
    let made = commit_keys(deps, &captured, export.path(), &tickets, row, epic).await?;
    let limits = PushLimits {
        base: &row.base_commit,
        paths: PushPaths::Under(&tickets),
    };
    let url = deps.poller.config().remote.clone();
    let pushed = deps
        .planning_remote
        .push(captured.repo(), &url, &made, &row.branch, &limits, None)
        .await;
    let files = match pushed {
        Ok(files) => files,
        Err(StepError::Inspect(InspectError::Refused(why))) => {
            let note = format!("Loom did not push the slicing (run {}): {why}", row.id);
            return refuse(deps, epic, row, &note).await;
        }
        Err(other) => return Err(other),
    };
    let base = deps.poller.config().branch.clone();
    let number = open_pr(deps, epic, row, &files, &base).await?;
    let runs = &deps.stores.runs;
    if runs.pr_for(&deps.planning_repo, number).await?.is_none() {
        runs.pr(&deps.planning_repo, number, epic, row.id).await?;
    }
    deps.driver.discard(row.id).await;
    Ok(())
}

/// Blocks the epic and drops the run's capture: its work is not pushed.
async fn refuse(
    deps: &StepDeps,
    epic: &ItemRef,
    row: &RunRow,
    note: &str,
) -> Result<(), StepError> {
    block::block(deps, epic, Some(row.id), note).await?;
    deps.driver.discard(row.id).await;
    Ok(())
}

/// Exports the run's snapshot into `into`; `Some(why)` when the snapshot is the worker's fault
/// (over the caps, two paths that are one file here).
async fn exported(captured: &Captured, into: &Path) -> Result<Option<String>, StepError> {
    let caps = export_caps(captured.repo());
    match Checkout::at(captured.repo().path())
        .export_tree(&captured.refs().snapshot, into, caps)
        .await
    {
        Ok(()) => Ok(None),
        Err(e @ (GateError::TooLarge(_) | GateError::PathClash { .. })) => Ok(Some(e.to_string())),
        Err(e) => Err(StepError::Plan(format!("cannot export the slicing: {e}"))),
    }
}

/// Gives the new stories their keys and reads the tree back. The inner `Err` is what is wrong with
/// the slicing: it cannot be keyed or read, or `loom plan check` finds an error. The same tree gives
/// the same answer, so it blocks the epic instead of failing the step again and again.
async fn keyed_and_clean(export: &Path, folder: &str) -> Result<Result<(), String>, StepError> {
    let (export, folder) = (export.to_path_buf(), folder.to_owned());
    tokio::task::spawn_blocking(move || {
        loom_plan::keys::assign(&export, Some(&folder)).map_err(|e| e.to_string())?;
        let repo = loom_plan::read(&export).map_err(|e| e.to_string())?;
        let error = loom_plan::check(&repo)
            .into_iter()
            .find(|f| f.severity == Severity::Error);
        error.map_or(Ok(()), |f| Err(format!("{}: {}", f.path, f.message)))
    })
    .await
    .map_err(|e| StepError::Plan(e.to_string()))
}

/// Commits what the export's `tickets/` folder has that the run's head has not: a Conventional
/// Commit with the run's trailer, under Loom's identity when it has one. Returns the commit to
/// push: the new one, or head when nothing differs.
async fn commit_keys(
    deps: &StepDeps,
    captured: &Captured,
    export: &Path,
    tickets: &str,
    row: &RunRow,
    epic: &ItemRef,
) -> Result<String, StepError> {
    let title = format!("feat: slice epic {} into stories", epic.key);
    let trailer = format!("Loom-Run: {}", row.id);
    let identity = deps
        .settings
        .identity
        .as_ref()
        .map(|who| (who.name.as_str(), who.email.as_str()));
    Ok(captured
        .repo()
        .commit_folder(&FolderCommit {
            run: row.id,
            head: &captured.refs().head,
            export,
            folder: tickets,
            message: &[&title, &trailer],
            identity,
        })
        .await?)
}

/// The number of the open slicing pull request of `row`'s branch, made now when there is none.
async fn open_pr(
    deps: &StepDeps,
    epic: &ItemRef,
    row: &RunRow,
    files: &[String],
    base: &str,
) -> Result<u64, StepError> {
    if let Some(open) = deps
        .gh_for(&deps.planning_repo)
        .find(&deps.planning_repo, &row.branch)
        .await?
        .filter(|pr| pr.state == "OPEN")
    {
        return Ok(open.number);
    }
    let title = format!("feat: slice epic {} into stories", epic.key);
    let mut stories = String::new();
    for file in files.iter().filter(|f| {
        Path::new(f)
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("md"))
    }) {
        let _ = writeln!(stories, "- `{file}`");
    }
    let body = format!(
        "Loom sliced epic `{}` into these stories:\n\n{stories}\nLoom-Run: {}\n",
        epic.key, row.id
    );
    Ok(deps
        .gh_for(&deps.planning_repo)
        .create(&deps.planning_repo, base, &row.branch, &title, &body)
        .await?)
}
