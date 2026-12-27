//! The audit task (spec P06 §5.8, R-g): it audits every component of the project once a night,
//! and a drift-paused component again as soon as its default branch has a new head (a merge).
//!
//! A failing audit pauses the component for drift and records compliance stories, which the
//! state sync pushes; a passing one clears the pause and closes the stories (decision 0034).
//! `schedule` holds the loop and the paused poll, `drift` what one audit result changes.

mod audited;
mod drift;
mod schedule;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use loom_core::component::{ComponentRef, StoryKind};
use loom_plan::PlanningRepo;
use loom_run::git::GitError;
use loom_store::StoreError;
use loom_store::component::ComponentStore;
use loom_store::state::StateStore;
use thiserror::Error;

use crate::audit_cmd;
use crate::gate_deps::Deps;
use crate::gate_target::{project_of, resolve};
use crate::poll::{PlanningClone, PlanningError};
use crate::state_sync::Clock;

pub use schedule::next_at;

/// When the task audits (R-v: plain values, no config file in P06).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuditConfig {
    /// The time of day, in UTC, of the nightly audit of every component.
    pub nightly_at: time::Time,
    /// How often the default branch of each drift-paused component is checked for a new head.
    pub paused_poll: Duration,
}

impl Default for AuditConfig {
    /// 03:00 UTC and 5 minutes (R-v).
    fn default() -> Self {
        Self {
            nightly_at: time::Time::MIDNIGHT + time::Duration::hours(3),
            paused_poll: Duration::from_mins(5),
        }
    }
}

/// What one audit of a component changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriftOutcome {
    /// Every rule passed or did not apply.
    Passed {
        /// Whether a drift pause was cleared.
        cleared: bool,
        /// How many open stories were closed as passed, for the state sync to drop in git.
        dropped: usize,
    },
    /// At least one rule failed: the component is paused for drift.
    Drift {
        /// The failing rules (`"R3"`, …), as the pause cause lists them.
        rules: BTreeSet<String>,
        /// The kinds of the compliance stories this audit recorded.
        opened: Vec<StoryKind>,
    },
}

/// An audit the task could not carry out.
#[derive(Debug, Error)]
pub enum AuditTaskError {
    /// The planning repo can't be read.
    #[error(transparent)]
    Plan(#[from] PlanningError),
    /// The planning repo has no readable `loom.toml`, so its project is unknown.
    #[error("the planning repo {} has no readable loom.toml", path.display())]
    NoProject {
        /// The planning repo.
        path: PathBuf,
    },
    /// The component's repository could not be audited (clone, GitHub, merged stories).
    #[error("cannot audit the component `{component}`")]
    Audit {
        /// The component.
        component: String,
        /// What failed.
        #[source]
        source: anyhow::Error,
    },
    /// A tool, git or read error kept rules from judging all of the component (gitleaks missing,
    /// say). The errors say nothing about the repository: the judged violations, also those of a
    /// rule that met an error, still pause the component and open their stories, but no pause is
    /// cleared, no story is closed as passed, and the head stays unaudited: the paused poll
    /// leaves it to the nightly audit.
    #[error(
        "the audit of `{component}` could not judge {}: {}{}",
        rules.join(", "),
        reasons.join("; "),
        paused_for(drift)
    )]
    Unjudged {
        /// The component.
        component: String,
        /// The rules an error kept from judging all of the rule (`"R10"`, …).
        rules: Vec<String>,
        /// The messages of those errors.
        reasons: Vec<String>,
        /// The judged failing rules the component was paused for; empty when none failed.
        drift: BTreeSet<String>,
    },
    /// The store failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// A git command failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// Every idempotency key of the head was used for other changes (the pause flipped that often
    /// at one head).
    #[error("no unused idempotency key is left for `{key}`")]
    Keys {
        /// The first key of the head.
        key: String,
    },
}

/// `; paused for drift on R2, R3` when `drift` names rules, else nothing.
fn paused_for(drift: &BTreeSet<String>) -> String {
    if drift.is_empty() {
        return String::new();
    }
    let rules: Vec<&str> = drift.iter().map(String::as_str).collect();
    format!("; paused for drift on {}", rules.join(", "))
}

/// The nightly and after-merge audits of one project's components.
pub struct AuditTask {
    /// The planning repo, read before every audit.
    plan: PlanningClone,
    /// GitHub, the App's id, the clones' folder, the secret scan and the merged stories.
    deps: Deps,
    /// Pauses and compliance stories.
    components: ComponentStore,
    /// P02's story states.
    states: StateStore,
    /// The source of time.
    clock: Arc<dyn Clock>,
    /// When to audit.
    config: AuditConfig,
}

impl AuditTask {
    /// A task for the planning repo `plan`.
    #[must_use]
    pub fn new(
        plan: PlanningClone,
        deps: Deps,
        components: ComponentStore,
        states: StateStore,
        clock: Arc<dyn Clock>,
        config: AuditConfig,
    ) -> Self {
        Self {
            plan,
            deps,
            components,
            states,
            clock,
            config,
        }
    }

    /// Audits the default branch head of `component` and handles the result (spec §5.8): a
    /// failing audit pauses the component for drift and records the compliance stories it lacks;
    /// a passing one clears the drift pause and closes the open stories. Auditing the same head
    /// again changes nothing.
    ///
    /// # Errors
    /// [`AuditTaskError`]: the plan, the clone, GitHub or the store failed, or a rule could not
    /// judge (then only the judged failures pause; see [`AuditTaskError::Unjudged`]).
    pub async fn audit_component(&self, component: &str) -> Result<DriftOutcome, AuditTaskError> {
        let plan = self.plan.read().await?;
        let project = self.project(&plan)?;
        let failed = |source| AuditTaskError::Audit {
            component: component.to_owned(),
            source,
        };
        let target = resolve(component, Some(&plan)).map_err(failed)?;
        let audited = audit_cmd::audit(Some(&plan), &target, &self.deps)
            .await
            .map_err(failed)?;
        let drift = drift::Drift {
            components: &self.components,
            states: &self.states,
            plan: &plan,
            component: ComponentRef {
                project,
                component: component.to_owned(),
            },
            head: &audited.head,
        };
        // Every rule an error kept from judging all of it: unjudged, or a judged fail that met an
        // error too.
        let unjudged = audited.report.with_errors();
        if !unjudged.is_empty() {
            // The judged failures are real: they pause as always, with their judged reasons
            // only. A pass is not judged. A stored drift rule this audit could not judge stays a
            // cause: it was not judged repaired.
            let judged = audited.report.judged();
            if !judged.passed() {
                let errored: BTreeSet<String> =
                    unjudged.iter().map(|r| r.rule.to_string()).collect();
                let kept = drift
                    .stored_rules()
                    .await?
                    .intersection(&errored)
                    .cloned()
                    .collect();
                drift.failed(&judged, kept).await?;
            }
            // The paused poll leaves this head to the nightly audit, which always audits.
            let mark = audited::Mark::Unjudged;
            audited::record(&audited.checkout, mark, &audited.branch, &audited.head).await?;
            return Err(AuditTaskError::Unjudged {
                component: component.to_owned(),
                rules: unjudged.iter().map(|r| r.rule.to_string()).collect(),
                reasons: unjudged.iter().flat_map(|r| r.errors().to_vec()).collect(),
                drift: judged.failed().iter().map(ToString::to_string).collect(),
            });
        }
        let outcome = if audited.report.passed() {
            drift.passed().await?
        } else {
            drift.failed(&audited.report, BTreeSet::new()).await?
        };
        // Only now is the head audited: a fetch alone (another command, a failed or unjudged
        // audit) leaves it new for the paused poll.
        let mark = audited::Mark::Audited;
        audited::record(&audited.checkout, mark, &audited.branch, &audited.head).await?;
        Ok(outcome)
    }

    /// The project of `plan`.
    fn project(&self, plan: &PlanningRepo) -> Result<String, AuditTaskError> {
        project_of(plan).ok_or_else(|| AuditTaskError::NoProject {
            path: self.plan.path().to_owned(),
        })
    }
}
