//! What is missing between the end of a run and its verdict (spec P05 §11.4): `captured` → `judged`.
//!
//! [`Driver::settle`] can be repeated from any point, also in another process than the one that ran the
//! worker. All it needs is the run's record, the clone, the capture folder and the inspection
//! repository. The writes come in this order, and each is repeated or skipped by the next settle:
//!
//! 1. the capture folder and the run's refs: until `captured_at` is stored they count for nothing, so
//!    the next settle removes them and captures afresh;
//! 2. `captured_at`, with the head and the dispatch log: from here on the capture is opened again
//!    ([`Driver::captured`]), and the clone is not needed any more;
//! 3. the clone goes;
//! 4. the verdict, or `closed_at` for a run that needs none;
//! 5. the capture of a closed run goes. What a crash leaves of it is in no unclosed run's name, so
//!    the sweep at the next start removes it.
//!
//! Two settles of one run never run at the same time: a run is its item's, and the reconciler has at
//! most one step of an item in progress. Every earlier process is gone when a server starts, and its
//! containers are removed before the first pass.

use loom_core::kit::Role;
use loom_core::run::{RawStreamStore, RunId, StopCause};
use loom_run::launcher::Launcher;
use loom_run::{WorkerClone, fault_of};
use loom_store::StoreError;
use loom_store::runs::RunRow;

use super::capture::Failure;
use super::{Captured, Driver, DriverError, RunPlan, judge};
use crate::verdict::{Check, Finding, Report};

/// What settling a run came to.
#[derive(Debug, Clone)]
pub enum Settled {
    /// The run has its verdict. One that did not pass is closed; the finish of a passed one is next.
    Judged(Report),
    /// The run needs no verdict (the decider escalated it, or Loom ended it) and is captured.
    Kept,
    /// The run needs no verdict and nothing of it could be captured; it is closed.
    NoCheckpoint,
}

/// Where the capture of a run that has none comes from.
enum Afresh {
    Captured(Box<Captured>),
    /// The worker's own clone cannot be captured: why.
    Refused(String),
    /// The clone is gone, and so is the run's work.
    Gone,
}

impl<L, S> Driver<L, S>
where
    L: Launcher + 'static,
    S: RawStreamStore + Clone + 'static,
{
    /// Does what is missing between the end of the run `row` of `plan` and its verdict: captures its
    /// clone, unless that is done, and judges it. A run that the decider escalated or that Loom ended
    /// is captured and not judged.
    ///
    /// The capture stays when a finish needs it (a passed run's, an escalated refiner's checkpoint);
    /// every other run is closed here.
    ///
    /// When the run's session or an earlier capture of it could not be stopped, that is tried again
    /// first, and nothing of the run is touched until it worked.
    ///
    /// # Errors
    /// [`DriverError::Settle`] for a fault of Loom's, [`DriverError::Store`] when the database fails:
    /// nothing of the run is lost, and the next settle goes on.
    pub async fn settle(&self, row: &RunRow, plan: &RunPlan) -> Result<Settled, DriverError> {
        self.stop_leftovers(row.id).await?;
        let captured = match self.captured(row, plan).await? {
            Some(captured) => Box::new(captured),
            None => match self.capture_afresh(row, plan).await? {
                Afresh::Captured(captured) => captured,
                Afresh::Refused(why) => return self.refused(row, plan, why).await,
                Afresh::Gone => {
                    tracing::warn!(run = %row.id, "the run's clone and capture are gone; it is interrupted");
                    self.runs.interrupt(row.id).await?;
                    self.discard(row.id, plan).await?;
                    return Ok(Settled::NoCheckpoint);
                }
            },
        };
        self.remove_clone(row.id).await;
        let escalated = self.runs.escalated(row.id).await?;
        let report = if completed(row) && !escalated {
            Some(self.judge(row, plan, &captured).await?)
        } else {
            None
        };
        if !to_finish(row.role, escalated, report.as_ref()) {
            self.discard(row.id, plan).await?;
        }
        Ok(report.map_or(Settled::Kept, Settled::Judged))
    }

    /// Removes what of `run` could not be stopped before: its session, or the container of a capture.
    async fn stop_leftovers(&self, run: RunId) -> Result<(), DriverError> {
        if self.is_stopped(run) {
            return Ok(());
        }
        self.launcher
            .abort(run)
            .await
            .map_err(|e| DriverError::Settle(fault_of::launch(&e)))?;
        self.note_stopped(run);
        tracing::info!(%run, "what was left running of the run is stopped now");
        Ok(())
    }

    /// The capture of the run `row` of `plan`, opened again from its folder and its refs; `None` when
    /// it has none yet, or when its data is gone.
    ///
    /// # Errors
    /// [`DriverError::Settle`] when Loom cannot read it.
    pub async fn captured(
        &self,
        row: &RunRow,
        plan: &RunPlan,
    ) -> Result<Option<Captured>, DriverError> {
        if row.captured_at.is_none() {
            return Ok(None);
        }
        self.capturing
            .reopen(&self.config.data_dir, row, plan, &self.remote_of(plan.role))
            .await
            .map_err(DriverError::Settle)
    }

    /// Captures the clone of `row` from the start, whatever an earlier try left, and stores that it
    /// is captured.
    async fn capture_afresh(&self, row: &RunRow, plan: &RunPlan) -> Result<Afresh, DriverError> {
        let run = row.id;
        let Some(worker) = WorkerClone::ended(&self.config, run) else {
            return Ok(Afresh::Gone);
        };
        let (data_dir, remote) = (&self.config.data_dir, self.remote_of(plan.role));
        let taken = self
            .capturing
            .take(data_dir, row, plan, &worker, &remote, self.is_stopped(run))
            .await;
        let captured = match taken {
            Ok(captured) => captured,
            Err(Failure::Worker(why)) => return Ok(Afresh::Refused(why)),
            Err(Failure::Loom { fault, may_run }) => {
                if may_run {
                    self.note_unstopped(run);
                }
                return Err(DriverError::Settle(fault));
            }
        };
        let log = captured.build_log().map_err(DriverError::Settle)?;
        self.runs.captured(run, &captured.refs().head, &log).await?;
        Ok(Afresh::Captured(Box::new(captured)))
    }

    /// The worker's clone cannot be captured, for the reason `why`. A run that completed is failed by
    /// it and uses its retry; one that ended another way keeps its cause.
    async fn refused(
        &self,
        row: &RunRow,
        plan: &RunPlan,
        why: String,
    ) -> Result<Settled, DriverError> {
        tracing::warn!(run = %row.id, "the worker's clone cannot be captured: {why}");
        if !completed(row) {
            self.discard(row.id, plan).await?;
            return Ok(Settled::NoCheckpoint);
        }
        let report = Report {
            failures: vec![Finding::new(Check::Capture, why)],
            notes: Vec::new(),
        };
        let cause = StopCause::Failed { exit_code: None };
        self.runs
            .capture_failed(row.id, &cause, &stored(row, &report)?)
            .await?;
        self.remove_data(row.id, plan).await;
        Ok(Settled::Judged(report))
    }

    /// Judges the captured run and stores its verdict.
    async fn judge(
        &self,
        row: &RunRow,
        plan: &RunPlan,
        captured: &Captured,
    ) -> Result<Report, DriverError> {
        let calls = self.runs.calls(row.id).await?;
        let (brief, prs) = (&row.inputs.brief, self.pr.as_ref());
        let report = judge::verdict(&self.capturing, plan, brief, captured, &calls, prs)
            .await
            .map_err(DriverError::Settle)?;
        self.runs
            .set_verdict(row.id, &stored(row, &report)?)
            .await?;
        Ok(report)
    }
}

/// Whether the worker of `row` did its work to the end, and nothing of it was lost since.
fn completed(row: &RunRow) -> bool {
    row.stop_cause == Some(StopCause::Completed) && row.interrupted_at.is_none()
}

/// The report as it is stored with the run.
fn stored(row: &RunRow, report: &Report) -> Result<serde_json::Value, StoreError> {
    serde_json::to_value(report).map_err(|e| StoreError::Corrupt {
        item: format!("run {}", row.id),
        detail: e.to_string(),
    })
}

/// Whether a finish step pushes the run's work later: a passed run's, or, of an escalated one, which
/// blocks its item whatever its check says, a refiner's checkpoint only.
fn to_finish(role: Role, escalated: bool, report: Option<&Report>) -> bool {
    if escalated {
        role == Role::Refiner
    } else {
        report.is_some_and(Report::passed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // An escalated run is blocked, whatever its check says (R-e), and only a refiner's work is then
    // pushed as its checkpoint: nobody would ever finish another's, or remove its capture.
    // AC: TU-05.4
    #[test]
    fn only_what_a_finish_step_pushes_keeps_its_capture() {
        let passed = Report::default();
        let failed = Report {
            failures: vec![Finding::new(Check::Role, "no")],
            notes: Vec::new(),
        };
        for role in [Role::Refiner, Role::Implementer, Role::Slicer] {
            assert!(to_finish(role, false, Some(&passed)), "{role}");
            assert!(!to_finish(role, false, Some(&failed)), "{role}");
            assert!(!to_finish(role, false, None), "{role}");
            assert_eq!(to_finish(role, true, None), role == Role::Refiner, "{role}");
        }
    }
}
