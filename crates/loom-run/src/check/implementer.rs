//! The implementer's check (R-l, R-u): everything committed and pushed, the pull request open, and
//! no final reviewer subagent started.
//!
//! "Pushed" means `git rev-parse @{u}` succeeds and equals `HEAD`. The one note line reads
//! `per-task reviews: <n>, final review: none, <b> blocked, other: <o>`: `n` counts the allowed
//! `TaskReviewer` starts of the dispatch log, `b` every start the hook denied, `o` every start of
//! no known template. With an allowed `FinalReviewer` the check fails and the note says
//! `final review: <k>`, `k` being the number of those starts.

use std::path::Path;

use super::{CheckError, Failure, PrView, Report, git};
use crate::dispatch::{self, Template};

pub(super) fn check(
    work: &Path,
    pr: &dyn Fn(&Path) -> Result<Option<PrView>, CheckError>,
) -> Result<Report, CheckError> {
    let mut report = Report::default();

    if !git::run_ok(work, &["status", "--porcelain"])?
        .trim()
        .is_empty()
    {
        report
            .failures
            .push(Failure::new("uncommitted changes in the work tree"));
    }
    let head = git::run_ok(work, &["rev-parse", "HEAD"])?;
    let upstream = git::run(work, &["rev-parse", "@{u}"])?;
    if !upstream.ok {
        report
            .failures
            .push(Failure::new("branch not pushed: it has no upstream"));
    } else if upstream.stdout.trim() != head.trim() {
        report
            .failures
            .push(Failure::new("branch not pushed: upstream is not at HEAD"));
    }

    match pr(work)? {
        None => report
            .failures
            .push(Failure::new("no pull request for this branch")),
        Some(view) if view.state != "OPEN" => report.failures.push(Failure::new(format!(
            "pull request is {}, not OPEN",
            view.state
        ))),
        Some(_) => {}
    }

    let log = dispatch::read(work).map_err(CheckError::Dispatch)?;
    let count = |keep: &dyn Fn(&dispatch::Entry) -> bool| log.iter().filter(|e| keep(e)).count();
    let reviews = count(&|e| e.allowed && e.template == Template::TaskReviewer);
    let blocked = count(&|e| !e.allowed);
    let other = count(&|e| e.template == Template::Other);
    let finals = count(&|e| e.allowed && e.template == Template::FinalReviewer);
    let final_note = if finals == 0 {
        "none".to_owned()
    } else {
        report.failures.push(Failure::new(
            "a final review was started: the final review is Loom's, not the implementer's",
        ));
        finals.to_string()
    };
    report.notes.push(format!(
        "per-task reviews: {reviews}, final review: {final_note}, {blocked} blocked, other: {other}"
    ));
    Ok(report)
}
