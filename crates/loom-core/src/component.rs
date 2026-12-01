//! A component's status: active, or paused by one or more causes (P06 spec §5.7).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

/// The kind of a [`PauseCause`], without its data. Orders as `Drift`, `Jann`, `RedMain`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PauseKind {
    /// The component drifts from the repo contract.
    Drift,
    /// Jann paused it.
    Jann,
    /// The main branch is red.
    RedMain,
}

/// Why a component is paused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum PauseCause {
    /// The audit found violated rules (`"R3"`, ...).
    Drift {
        /// The violated rules.
        rules: BTreeSet<String>,
    },
    /// Jann paused it by hand.
    Jann,
    /// The main branch is red.
    RedMain,
}

impl PauseCause {
    /// The kind of this cause.
    #[must_use]
    pub fn kind(&self) -> PauseKind {
        match self {
            PauseCause::Drift { .. } => PauseKind::Drift,
            PauseCause::Jann => PauseKind::Jann,
            PauseCause::RedMain => PauseKind::RedMain,
        }
    }
}

/// A component's status. Build `Paused` only through [`ComponentStatus::with`] and
/// [`ComponentStatus::without`]: they keep `causes` sorted by kind, at most one per kind, and
/// never produce an empty `Paused`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ComponentStatus {
    /// Nothing holds the component back.
    Active,
    /// One or more causes hold it back.
    Paused {
        /// The causes, sorted by kind, no two of the same kind.
        causes: Vec<PauseCause>,
    },
}

impl ComponentStatus {
    /// Adds `cause`, replacing an existing cause of the same kind.
    #[must_use]
    pub fn with(self, cause: PauseCause) -> ComponentStatus {
        let mut causes = match self {
            ComponentStatus::Active => Vec::new(),
            ComponentStatus::Paused { causes } => causes,
        };
        causes.retain(|c| c.kind() != cause.kind());
        causes.push(cause);
        causes.sort_by_key(PauseCause::kind);
        ComponentStatus::Paused { causes }
    }

    /// Removes the cause of `kind`; removing the last one gives `Active`.
    #[must_use]
    pub fn without(self, kind: PauseKind) -> ComponentStatus {
        match self {
            ComponentStatus::Active => ComponentStatus::Active,
            ComponentStatus::Paused { mut causes } => {
                causes.retain(|c| c.kind() != kind);
                if causes.is_empty() {
                    ComponentStatus::Active
                } else {
                    ComponentStatus::Paused { causes }
                }
            }
        }
    }
}

/// What a run is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunPurpose {
    /// A compliance story, which fixes drift.
    Compliance,
    /// Anything else.
    Other,
}

/// The kind of a compliance story.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StoryKind {
    /// A story that changes files.
    Files,
    /// A story that changes repo settings.
    Settings,
}

/// Whether a run of `purpose` may start on a component with `status`: always when active; when
/// paused only by drift, only for compliance; otherwise never.
#[must_use]
pub fn may_start(status: &ComponentStatus, purpose: RunPurpose) -> bool {
    match status {
        ComponentStatus::Active => true,
        ComponentStatus::Paused { causes } => {
            purpose == RunPurpose::Compliance && causes.iter().all(|c| c.kind() == PauseKind::Drift)
        }
    }
}

/// Names a component of a project.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ComponentRef {
    /// The project.
    pub project: String,
    /// The component within it.
    pub component: String,
}

/// A component's status in its stored form.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ComponentSnapshot {
    /// Which component.
    pub component: ComponentRef,
    /// Its status.
    pub status: ComponentStatus,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drift(rules: &[&str]) -> PauseCause {
        PauseCause::Drift {
            rules: rules.iter().map(ToString::to_string).collect(),
        }
    }

    fn paused(causes: Vec<PauseCause>) -> ComponentStatus {
        ComponentStatus::Paused { causes }
    }

    // AC: TU-06.4
    #[test]
    fn active_may_start_everything() {
        assert!(may_start(&ComponentStatus::Active, RunPurpose::Compliance));
        assert!(may_start(&ComponentStatus::Active, RunPurpose::Other));
    }

    // AC: TU-06.4
    #[test]
    fn drift_only_lets_compliance_start() {
        let s = paused(vec![drift(&["R3"])]);
        assert!(may_start(&s, RunPurpose::Compliance));
        assert!(!may_start(&s, RunPurpose::Other));
    }

    // AC: TU-06.4
    #[test]
    fn any_other_cause_stops_everything() {
        for causes in [
            vec![drift(&["R3"]), PauseCause::Jann],
            vec![PauseCause::RedMain],
            vec![PauseCause::Jann],
        ] {
            let s = paused(causes);
            assert!(!may_start(&s, RunPurpose::Compliance));
            assert!(!may_start(&s, RunPurpose::Other));
        }
    }

    // AC: TU-06.4
    #[test]
    fn with_replaces_drift_rules() {
        let s = ComponentStatus::Active
            .with(drift(&["R3"]))
            .with(drift(&["R2"]));
        assert_eq!(s, paused(vec![drift(&["R2"])]));
    }

    // AC: TU-06.4
    #[test]
    fn with_keeps_causes_sorted_by_kind() {
        let s = ComponentStatus::Active
            .with(PauseCause::RedMain)
            .with(PauseCause::Jann)
            .with(drift(&["R1"]));
        assert_eq!(
            s,
            paused(vec![drift(&["R1"]), PauseCause::Jann, PauseCause::RedMain])
        );
    }

    // AC: TU-06.4
    #[test]
    fn without_last_cause_is_active() {
        let s = ComponentStatus::Active.with(PauseCause::Jann);
        assert_eq!(s.without(PauseKind::Jann), ComponentStatus::Active);
    }

    // AC: TU-06.4
    #[test]
    fn without_keeps_other_causes() {
        let s = ComponentStatus::Active
            .with(PauseCause::Jann)
            .with(PauseCause::RedMain);
        assert_eq!(
            s.without(PauseKind::Jann),
            paused(vec![PauseCause::RedMain])
        );
    }

    // AC: TU-06.4
    #[test]
    fn serde_round_trip() {
        let s = paused(vec![drift(&["R2", "R3"])]);
        let json = serde_json::to_string(&s).unwrap();
        assert_eq!(
            json,
            r#"{"paused":{"causes":[{"kind":"drift","rules":["R2","R3"]}]}}"#
        );
        assert_eq!(serde_json::from_str::<ComponentStatus>(&json).unwrap(), s);
    }
}
