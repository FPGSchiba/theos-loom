//! When the task audits (spec P06 §5.8, R-g): every component once a night at `nightly_at`, and
//! a drift-paused component whenever `git ls-remote` shows a new head on its default branch.
//!
//! The head the last finished audit saw, and the last head an audit could not judge, are refs in
//! Loom's own clone (`audited`), which nothing else writes, so the poll keeps no state of its
//! own: after a restart it compares against git (T6). The clone's branches are no measure:
//! `loom audit`, `loom contract` and a failed audit fetch them too.

use std::ffi::OsStr;
use std::time::{Duration, SystemTime};

use loom_core::component::{ComponentStatus, PauseKind};
use loom_plan::PlanningRepo;
use loom_run::git;
use time::OffsetDateTime;
use tokio_util::sync::CancellationToken;

use super::audited::{self, Mark};
use super::{AuditTask, AuditTaskError};
use crate::gate_target::{clone_of, default_branch, resolve};

/// The first moment after `after` whose time of day, in UTC, is `at`.
#[must_use]
pub fn next_at(after: SystemTime, at: time::Time) -> SystemTime {
    let now = OffsetDateTime::from(after);
    let today = now.replace_time(at);
    if today > now {
        today.into()
    } else {
        today
            .checked_add(time::Duration::DAY)
            .unwrap_or(today)
            .into()
    }
}

impl AuditTask {
    /// Runs the nightly audit and the paused poll until `cancel` is cancelled. A failing audit of
    /// one component is logged and does not stop the others or the loop.
    ///
    /// # Errors
    /// [`AuditTaskError`] when the planning repo can't be read, or names no project, at start.
    pub async fn run(&self, cancel: CancellationToken) -> Result<(), AuditTaskError> {
        let plan = loom_plan::read(&self.plan)?;
        self.project(&plan)?;
        let start = self.clock.now();
        let mut nightly = next_at(start, self.config.nightly_at);
        let mut poll = start + self.config.paused_poll;
        loop {
            let now = self.clock.now();
            if now >= nightly {
                self.audit_all().await;
                nightly = next_at(now, self.config.nightly_at);
            }
            if now >= poll {
                self.poll_paused().await;
                poll = self.clock.now() + self.config.paused_poll;
            }
            let wait = nightly
                .min(poll)
                .duration_since(self.clock.now())
                .unwrap_or(Duration::ZERO);
            tokio::select! {
                () = cancel.cancelled() => return Ok(()),
                () = self.clock.sleep(wait) => {}
            }
        }
    }

    /// The nightly audit: every component of the project.
    async fn audit_all(&self) {
        let plan = match loom_plan::read(&self.plan) {
            Ok(plan) => plan,
            Err(error) => {
                tracing::error!(%error, "the nightly audit cannot read the planning repo");
                return;
            }
        };
        tracing::info!("the nightly audit starts");
        for component in &plan.components {
            self.audit_logged(&component.id).await;
        }
    }

    /// The paused poll: audits each drift-paused component whose default branch has a new head.
    async fn poll_paused(&self) {
        let paused = async {
            let plan = loom_plan::read(&self.plan)?;
            let project = self.project(&plan)?;
            let snapshots = self.components.snapshot(&project).await?;
            Ok::<_, AuditTaskError>((plan, snapshots))
        };
        let (plan, snapshots) = match paused.await {
            Ok(found) => found,
            Err(error) => {
                tracing::error!(error = %error_chain(&error), "the paused poll failed");
                return;
            }
        };
        for snapshot in snapshots {
            let ComponentStatus::Paused { causes } = &snapshot.status else {
                continue;
            };
            if !causes.iter().any(|c| c.kind() == PauseKind::Drift) {
                continue;
            }
            let component = &snapshot.component.component;
            match self.has_new_head(&plan, component).await {
                Ok(true) => self.audit_logged(component).await,
                Ok(false) => {}
                Err(error) => {
                    tracing::warn!(%component, error = %error_chain(&error), "cannot read the default branch head");
                }
            }
        }
    }

    /// Whether the remote's default branch head of `component` differs from the head the last
    /// finished audit recorded (none recorded counts as new) and from the last head an audit
    /// could not judge, which is left to the nightly audit: re-auditing it every poll would only
    /// meet the same tool error again.
    async fn has_new_head(
        &self,
        plan: &PlanningRepo,
        component: &str,
    ) -> Result<bool, AuditTaskError> {
        let failed = |source| AuditTaskError::Audit {
            component: component.to_owned(),
            source,
        };
        let target = resolve(component, Some(plan)).map_err(failed)?;
        let checkout = clone_of(&target, &self.deps).await.map_err(failed)?;
        let branch = default_branch(&target, &checkout).await.map_err(failed)?;
        let head_ref = format!("refs/heads/{branch}");
        let args: [&OsStr; 4] = [
            "ls-remote".as_ref(),
            "origin".as_ref(),
            "--".as_ref(),
            head_ref.as_ref(),
        ];
        let listed = git::run_network(Some(checkout.path()), &args, git::FETCH_LIMIT).await?;
        let Some(remote) = listed.split_whitespace().next() else {
            return Ok(false);
        };
        for mark in [Mark::Audited, Mark::Unjudged] {
            if audited::read(&checkout, mark, &branch).await?.as_deref() == Some(remote) {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Audits `component` and logs the outcome or the error.
    async fn audit_logged(&self, component: &str) {
        match self.audit_component(component).await {
            Ok(outcome) => tracing::info!(%component, ?outcome, "audited"),
            Err(error) => {
                tracing::error!(%component, error = %error_chain(&error), "the audit failed");
            }
        }
    }
}

/// `error` and its sources, joined with `: `.
fn error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(next) = source {
        text.push_str(": ");
        text.push_str(&next.to_string());
        source = next.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    fn three() -> time::Time {
        time::Time::MIDNIGHT + time::Duration::hours(3)
    }

    // AC: TU-06.4
    #[test]
    fn before_the_time_it_is_today() {
        assert_eq!(next_at(at(3600), three()), at(3 * 3600));
    }

    // AC: TU-06.4
    #[test]
    fn at_or_after_the_time_it_is_tomorrow() {
        assert_eq!(next_at(at(3 * 3600), three()), at(27 * 3600));
        assert_eq!(next_at(at(5 * 3600), three()), at(27 * 3600));
    }

    // AC: TU-06.4
    #[test]
    fn an_error_chain_names_every_source() {
        let error = AuditTaskError::Audit {
            component: "web".to_owned(),
            source: anyhow::anyhow!("no route").context("cannot clone"),
        };
        assert_eq!(
            error_chain(&error),
            "cannot audit the component `web`: cannot clone: no route"
        );
    }
}
