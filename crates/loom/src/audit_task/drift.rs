//! What one audit result changes (spec P06 §5.8, R-l, R-m, R-o, R-p): the drift pause and the
//! compliance stories of one component.
//!
//! Every step first reads what is stored and changes only what differs, so auditing the same
//! head again (after a restart, T6) neither stacks pauses nor opens a second story.

use std::collections::BTreeSet;

use loom_core::component::{ComponentRef, ComponentStatus, PauseCause, PauseKind, StoryKind};
use loom_core::state::{Actor, ItemKind, ItemStatus, StoryStatus};
use loom_gate::compliance::{kind_of, render_story, story_key_after};
use loom_gate::report::{Report, RuleId};
use loom_plan::PlanningRepo;
use loom_store::StoreError;
use loom_store::component::{
    ComplianceStory, ComponentStore, NewComplianceStory, PauseChange, PauseRequest, StoryClose,
};
use loom_store::state::StateStore;

use super::{AuditTaskError, DriftOutcome};

/// How many idempotency keys one head may use: one per pause change at that head.
const KEYS_PER_HEAD: u32 = 1000;

/// The kinds of story, in the order a failing audit records them.
const KINDS: [StoryKind; 2] = [StoryKind::Settings, StoryKind::Files];

/// One component's audit result, about to be applied.
pub(super) struct Drift<'a> {
    /// Pauses and compliance stories.
    pub(super) components: &'a ComponentStore,
    /// P02's story states.
    pub(super) states: &'a StateStore,
    /// The planning repo, as read for this audit.
    pub(super) plan: &'a PlanningRepo,
    /// The component.
    pub(super) component: ComponentRef,
    /// The audited head.
    pub(super) head: &'a str,
}

impl Drift<'_> {
    /// The audit failed: pause for drift with the failing rules and `kept` (R-l), close the
    /// stories that reached a final state, and record a story for each kind of failing rule that
    /// has no open story (R-m, R-o).
    ///
    /// `kept` are the stored drift rules an error kept this audit from judging: they stay causes
    /// until an audit judges them, and get no new story.
    pub(super) async fn failed(
        &self,
        report: &Report,
        kept: BTreeSet<String>,
    ) -> Result<DriftOutcome, AuditTaskError> {
        let failing = report.failed();
        let mut rules = names(failing.iter().copied());
        rules.extend(kept);
        self.ensure(PauseChange::Pause(PauseCause::Drift {
            rules: rules.clone(),
        }))
        .await?;

        let mut open = Vec::new();
        for story in self.components.open_stories(&self.component).await? {
            if self.is_final(&story).await? {
                self.components.close(story.id, StoryClose::Final).await?;
            } else {
                open.push(story.kind);
            }
        }

        let mut taken = self.components.story_keys(&self.component.project).await?;
        let mut opened = Vec::new();
        for kind in KINDS {
            let covered = names(failing.iter().copied().filter(|r| kind_of(*r) == kind));
            if covered.is_empty() || open.contains(&kind) {
                continue;
            }
            let id = &self.component.component;
            let key = story_key_after(self.plan, id, &taken);
            let story = NewComplianceStory {
                component: self.component.clone(),
                kind,
                key: key.clone(),
                rules: covered,
                text: render_story(kind, &key, report, id),
            };
            match self.components.open_story(&story).await {
                Ok(_) => {
                    tracing::info!(component = %id, %key, ?kind, "compliance story recorded");
                    taken.push(key);
                    opened.push(kind);
                }
                // Another audit recorded one meanwhile (R-o): it stands.
                Err(StoreError::StoryOpen { .. }) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(DriftOutcome::Drift { rules, opened })
    }

    /// The audit passed: clear the drift pause and close the open stories (R-o). A story in a
    /// final state is closed as final; a `files` story with a run under way is left to finish;
    /// every other one is closed as passed, for the state sync to drop (R-p).
    pub(super) async fn passed(&self) -> Result<DriftOutcome, AuditTaskError> {
        let cleared = self.ensure(PauseChange::Clear(PauseKind::Drift)).await?;
        let mut dropped = 0;
        for story in self.components.open_stories(&self.component).await? {
            if self.is_final(&story).await? {
                self.components.close(story.id, StoryClose::Final).await?;
            } else if story.kind == StoryKind::Files && self.run_under_way(&story).await? {
                tracing::info!(key = %story.key, "a run is under way on the story: it is left");
            } else {
                self.components.close(story.id, StoryClose::Passed).await?;
                dropped += 1;
            }
        }
        Ok(DriftOutcome::Passed { cleared, dropped })
    }

    /// The rules the component is paused for drift on; empty when it has no drift cause.
    pub(super) async fn stored_rules(&self) -> Result<BTreeSet<String>, AuditTaskError> {
        let causes = match self.components.status(&self.component).await? {
            ComponentStatus::Active => Vec::new(),
            ComponentStatus::Paused { causes } => causes,
        };
        for cause in causes {
            if let PauseCause::Drift { rules } = cause {
                return Ok(rules);
            }
        }
        Ok(BTreeSet::new())
    }

    /// Applies `change` unless the stored status already shows it; returns whether it changed.
    ///
    /// The idempotency key is `audit:<component>:<head>`. A head can see more than one change
    /// (Jann repairs a setting without a commit, and it drifts again): a key the head used for
    /// another change, or for this one before a later change undid it, is passed over for the
    /// next, `audit:<component>:<head>:<n>`.
    async fn ensure(&self, change: PauseChange) -> Result<bool, AuditTaskError> {
        if shows(&self.components.status(&self.component).await?, &change) {
            return Ok(false);
        }
        let first = format!("audit:{}:{}", self.component.component, self.head);
        for n in 1..=KEYS_PER_HEAD {
            let idempotency_key = if n == 1 {
                first.clone()
            } else {
                format!("{first}:{n}")
            };
            let request = PauseRequest {
                component: self.component.clone(),
                change: change.clone(),
                actor: Actor::Loom,
                idempotency_key,
            };
            match self.components.change(&request).await {
                Ok(_) | Err(StoreError::IdempotencyMismatch { .. }) => {}
                Err(error) => return Err(error.into()),
            }
            // A replay returns the stored result without changing anything: look again.
            if shows(&self.components.status(&self.component).await?, &change) {
                return Ok(true);
            }
        }
        Err(AuditTaskError::Keys { key: first })
    }

    /// Whether `story` reached a final state: merged in P02's store, or dropped in the plan.
    async fn is_final(&self, story: &ComplianceStory) -> Result<bool, AuditTaskError> {
        if self.dropped_in_plan(&story.key) {
            return Ok(true);
        }
        Ok(self.state(story).await? == Some(ItemStatus::Story(StoryStatus::Merged)))
    }

    /// Whether a run has started on `story`: it has a state, and the state is not `queued`.
    async fn run_under_way(&self, story: &ComplianceStory) -> Result<bool, AuditTaskError> {
        Ok(self
            .state(story)
            .await?
            .is_some_and(|s| s != ItemStatus::Story(StoryStatus::Queued)))
    }

    /// The state of `story` in P02's store; `None` when it has none.
    async fn state(&self, story: &ComplianceStory) -> Result<Option<ItemStatus>, AuditTaskError> {
        Ok(self
            .states
            .current(&self.component.project, ItemKind::Story, &story.key)
            .await?
            .map(|snapshot| snapshot.status))
    }

    /// Whether the plan has the story `key` of the component, dropped.
    fn dropped_in_plan(&self, key: &str) -> bool {
        self.plan
            .components
            .iter()
            .filter(|c| c.id == self.component.component)
            .flat_map(|c| &c.backlog)
            .any(|s| s.key().is_some_and(|k| k.to_string() == key) && s.is_dropped())
    }
}

/// The names of `rules` (`"R3"`, …).
fn names(rules: impl Iterator<Item = RuleId>) -> BTreeSet<String> {
    rules.map(|r| r.to_string()).collect()
}

/// Whether `status` already shows `change`.
fn shows(status: &ComponentStatus, change: &PauseChange) -> bool {
    let causes: &[PauseCause] = match status {
        ComponentStatus::Active => &[],
        ComponentStatus::Paused { causes } => causes,
    };
    match change {
        PauseChange::Pause(cause) => causes.contains(cause),
        PauseChange::Clear(kind) => causes.iter().all(|c| c.kind() != *kind),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drift(rules: &[&str]) -> PauseCause {
        PauseCause::Drift {
            rules: rules.iter().map(ToString::to_string).collect(),
        }
    }

    // AC: TU-06.4
    #[test]
    fn a_pause_shows_only_with_the_same_rules() {
        let paused = ComponentStatus::Active.with(drift(&["R3"]));
        assert!(shows(&paused, &PauseChange::Pause(drift(&["R3"]))));
        assert!(!shows(&paused, &PauseChange::Pause(drift(&["R2", "R3"]))));
        assert!(!shows(
            &ComponentStatus::Active,
            &PauseChange::Pause(drift(&["R3"]))
        ));
    }

    // AC: TU-06.4
    #[test]
    fn a_clear_shows_when_no_cause_of_its_kind_is_left() {
        let jann = ComponentStatus::Active.with(PauseCause::Jann);
        assert!(shows(&jann, &PauseChange::Clear(PauseKind::Drift)));
        assert!(shows(
            &ComponentStatus::Active,
            &PauseChange::Clear(PauseKind::Drift)
        ));
        let both = jann.with(drift(&["R1"]));
        assert!(!shows(&both, &PauseChange::Clear(PauseKind::Drift)));
    }
}
