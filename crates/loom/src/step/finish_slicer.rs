//! `finish` of a slicer (R-o): in the run's clone of the planning repo, keys the new stories, checks
//! the planning repo, commits what the stop hook left, checks that only the epic's `tickets/`
//! folder changed, pushes the slicing branch with the planning token and opens the pull request.

use std::fmt::Write as _;
use std::path::Path;

use loom_core::state::ItemRef;
use loom_plan::Severity;
use loom_run::git;
use loom_store::runs::RunRow;

use super::{StepDeps, StepError, block};

/// Opens the slicing pull request for the slicer run `row` of `epic`.
pub(super) async fn run(deps: &StepDeps, epic: &ItemRef, row: &RunRow) -> Result<(), StepError> {
    let work = deps.driver.work_dir(row.id);
    if !work.is_dir() {
        // The clone went with a restart: Loom's own interruption, not a failure (R-e).
        tracing::warn!(run = %row.id, "the slicer's clone is gone; the run is interrupted");
        return Ok(deps.stores.runs.interrupt(row.id).await?);
    }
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
    if !keyed_and_clean(&work, &folder).await? {
        let note = format!(
            "the slicing (run {}) leaves the planning repo with errors in `loom plan check`",
            row.id
        );
        return refuse(deps, epic, row, &note).await;
    }
    commit_leftovers(deps, &work, &tickets, row, epic).await?;
    let base = deps.poller.config().branch.clone();
    let files = changed(&work, &base).await?;
    let outside: Vec<&String> = files
        .iter()
        .filter(|f| !f.starts_with(&format!("{tickets}/")) && !f.starts_with("_bmad/"))
        .collect();
    if !outside.is_empty() {
        let names: Vec<&str> = outside.iter().map(|f| f.as_str()).collect();
        let note = format!(
            "the slicing (run {}) changed files outside `{tickets}/`: {}",
            row.id,
            names.join(", ")
        );
        return refuse(deps, epic, row, &note).await;
    }
    let head = git::run_str(Some(&work), &["rev-parse", "HEAD"]).await?;
    let url = deps.poller.config().remote.clone();
    deps.planning_remote
        .push(&work, &url, &head, &row.branch)
        .await?;
    let number = open_pr(deps, &work, epic, row, &files, &base).await?;
    let runs = &deps.stores.runs;
    if runs.pr_for(&deps.planning_repo, number).await?.is_none() {
        runs.pr(&deps.planning_repo, number, epic, row.id).await?;
    }
    deps.driver.discard(row.id);
    Ok(())
}

/// Blocks the epic and drops the run's clone: its work is not pushed.
async fn refuse(
    deps: &StepDeps,
    epic: &ItemRef,
    row: &RunRow,
    note: &str,
) -> Result<(), StepError> {
    block::block(deps, epic, Some(row.id), note).await?;
    deps.driver.discard(row.id);
    Ok(())
}

/// Gives the new stories their keys and reads the tree back; whether `loom plan check` finds no
/// error.
async fn keyed_and_clean(work: &Path, folder: &str) -> Result<bool, StepError> {
    let (work, folder) = (work.to_path_buf(), folder.to_owned());
    tokio::task::spawn_blocking(move || {
        loom_plan::keys::assign(&work, Some(&folder))
            .map_err(|e| StepError::Plan(e.to_string()))?;
        let repo = loom_plan::read(&work).map_err(|e| StepError::Plan(e.to_string()))?;
        Ok(!loom_plan::check(&repo)
            .iter()
            .any(|f| f.severity == Severity::Error))
    })
    .await
    .map_err(|e| StepError::Plan(e.to_string()))?
}

/// `git <args>` in `work`, with Loom's identity when it has one.
async fn git_as_loom(deps: &StepDeps, work: &Path, args: &[&str]) -> Result<String, StepError> {
    // The clone is the worker's: its hooks do not run as Loom.
    let mut full: Vec<String> = vec!["-c".to_owned(), "core.hooksPath=/dev/null".to_owned()];
    if let Some(who) = &deps.settings.identity {
        full.extend([
            "-c".to_owned(),
            format!("user.name={}", who.name),
            "-c".to_owned(),
            format!("user.email={}", who.email),
        ]);
    }
    full.extend(args.iter().map(|a| (*a).to_owned()));
    let refs: Vec<&str> = full.iter().map(String::as_str).collect();
    Ok(git::run_str(Some(work), &refs).await?)
}

/// Commits what the epic's `tickets/` folder has uncommitted: a Conventional Commit with the run's
/// trailer.
async fn commit_leftovers(
    deps: &StepDeps,
    work: &Path,
    tickets: &str,
    row: &RunRow,
    epic: &ItemRef,
) -> Result<(), StepError> {
    if !work.join(tickets).exists() {
        return Ok(());
    }
    git_as_loom(deps, work, &["add", "-A", "--", tickets]).await?;
    if git_as_loom(deps, work, &["diff", "--cached", "--name-only"])
        .await?
        .is_empty()
    {
        return Ok(());
    }
    let title = format!("feat: slice epic {} into stories", epic.key);
    let trailer = format!("Loom-Run: {}", row.id);
    git_as_loom(deps, work, &["commit", "-q", "-m", &title, "-m", &trailer]).await?;
    Ok(())
}

/// The files the slicing changed against `base`: committed, and any left uncommitted.
async fn changed(work: &Path, base: &str) -> Result<Vec<String>, StepError> {
    let range = format!("origin/{base}...HEAD");
    let committed = git::run_str(Some(work), &["diff", "--name-only", &range]).await?;
    let left = git::run_str(
        Some(work),
        &["ls-files", "--modified", "--others", "--exclude-standard"],
    )
    .await?;
    let mut files: Vec<String> = committed
        .lines()
        .chain(left.lines())
        .map(str::to_owned)
        .collect();
    files.sort();
    files.dedup();
    Ok(files)
}

/// The number of the open slicing pull request of `row`'s branch, made now when there is none.
async fn open_pr(
    deps: &StepDeps,
    work: &Path,
    epic: &ItemRef,
    row: &RunRow,
    files: &[String],
    base: &str,
) -> Result<u64, StepError> {
    if let Some(open) = deps
        .gh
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
        .gh
        .create(work, base, &row.branch, &title, &body)
        .await?)
}
