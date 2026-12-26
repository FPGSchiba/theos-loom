//! Gathers what the reconciler decides from (spec P05 R-c): the poll of the planning repo, the
//! states, runs, pull requests, verdicts and component status in PostgreSQL, as one
//! [`Facts`]. Nothing here decides anything; `loom_core::reconcile::next_steps` does.
//!
//! One module per group of fields: `subjects` (which items there are), `changes` (`changed` and
//! `intake`), `gating` (`waits_for`), `runs` and `prs`.

mod changes;
mod gating;
mod prs;
mod runs;
mod subjects;

use std::collections::{HashMap, HashSet};

use loom_core::component::{ComponentRef, ComponentStatus, RunPurpose};
use loom_core::reconcile::{Facts, ItemFacts, SlicingMode};
use loom_core::run::RunId;
use loom_core::state::{ItemKind, ItemSnapshot};
use loom_store::PgPool;
use loom_store::StoreError;
use loom_store::component::ComponentStore;
use loom_store::runs::RunStore;
use loom_store::seen::SeenStore;
use loom_store::state::StateStore;
use loom_store::verdicts::VerdictStore;
use thiserror::Error;
use time::OffsetDateTime;

use crate::poll::Poll;
use subjects::Subject;

/// The stores one pass reads.
#[derive(Debug, Clone)]
pub struct Stores {
    /// Current states and move history (P02).
    pub state: StateStore,
    /// Run records and the pull requests of runs.
    pub runs: RunStore,
    /// The content hashes seen last.
    pub seen: SeenStore,
    /// The decider's verdicts.
    pub verdicts: VerdictStore,
    /// Component status (P06).
    pub components: ComponentStore,
}

impl Stores {
    /// Every store on `pool`; the migrations must have run.
    #[must_use]
    pub fn new(pool: &PgPool) -> Self {
        Self {
            state: StateStore::new(pool.clone()),
            runs: RunStore::new(pool.clone()),
            seen: SeenStore::new(pool.clone()),
            verdicts: VerdictStore::new(pool.clone()),
            components: ComponentStore::new(pool.clone()),
        }
    }
}

/// What a pass knows from outside the stores.
#[derive(Debug, Clone, Copy)]
pub struct GatherInput<'a> {
    /// What the planning poller found.
    pub poll: &'a Poll,
    /// The project.
    pub project: &'a str,
    /// The planning repo as `owner/name`: the repo of its slicing PRs.
    pub planning_repo: &'a str,
    /// The runs that run in this server now; an open record not in it was left by a restart.
    pub running_here: &'a HashSet<RunId>,
    /// The items that had a step in progress before anything else of this pass was read.
    pub in_flight: &'a HashSet<(ItemKind, String)>,
    /// When this server started: an `AuthFailed` run since then stops all runs (R-e).
    pub server_started: OffsetDateTime,
    /// How many runs may run at once (R-d).
    pub max_runs: usize,
    /// The time of the pass, as a Unix timestamp in seconds.
    pub now: i64,
    /// How often the reconciler polls: a rate limit without a known reset holds runs back this
    /// long after the run that hit it ended (R-e).
    pub poll_interval: std::time::Duration,
}

/// A pass whose facts could not be gathered.
#[derive(Debug, Error)]
pub enum FactsError {
    /// A store failed.
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What every field group reads from.
struct Cx<'a> {
    stores: &'a Stores,
    input: &'a GatherInput<'a>,
    /// Current states by kind and key.
    states: HashMap<(ItemKind, String), ItemSnapshot>,
    /// The status of each component that has an item.
    components: HashMap<String, ComponentStatus>,
}

/// Builds the [`Facts`] of one pass.
///
/// Items that the poll left out (a file that doesn't parse, `loom plan check` errors) are not in
/// the facts, and neither are their states: nothing moves an item whose planning file is broken.
///
/// # Errors
/// [`FactsError`] when a store fails.
pub async fn gather(stores: &Stores, input: &GatherInput<'_>) -> Result<Facts, FactsError> {
    let states: HashMap<(ItemKind, String), ItemSnapshot> = stores
        .state
        .snapshot(input.project)
        .await?
        .into_iter()
        .map(|snap| ((snap.item.kind, snap.item.key.clone()), snap))
        .collect();
    let subjects = subjects::of(input, &states);
    let mut components = HashMap::new();
    for subject in &subjects {
        let name = &subject.item.component;
        if !components.contains_key(name) {
            let reference = ComponentRef {
                project: input.project.to_owned(),
                component: name.clone(),
            };
            components.insert(name.clone(), stores.components.status(&reference).await?);
        }
    }
    let cx = Cx {
        stores,
        input,
        states,
        components,
    };
    let mut items = Vec::with_capacity(subjects.len());
    for subject in &subjects {
        items.push(item_facts(&cx, subject).await?);
    }
    Ok(Facts {
        items,
        running: runs::running(&cx).await?,
        max_runs: input.max_runs,
        now: input.now,
        auth_failed: stores.runs.auth_failed_since(input.server_started).await?,
        rate_limited_until: rate_limited_until(stores, input).await?,
    })
}

/// Until when the account's rate limit holds every run back (R-e): the latest rate-limited run's
/// reset, or one poll interval after it ended when the reset is unknown, so that no run restarts
/// at once into the same limit.
async fn rate_limited_until(
    stores: &Stores,
    input: &GatherInput<'_>,
) -> Result<Option<i64>, FactsError> {
    let Some(limit) = stores.runs.latest_rate_limit().await? else {
        return Ok(None);
    };
    let wait = i64::try_from(input.poll_interval.as_secs()).unwrap_or(i64::MAX);
    Ok(Some(limit.resets_at.unwrap_or_else(|| {
        limit.ended_at.unix_timestamp().saturating_add(wait.max(1))
    })))
}

async fn item_facts(cx: &Cx<'_>, subject: &Subject<'_>) -> Result<ItemFacts, FactsError> {
    let status = subject.status(cx);
    Ok(ItemFacts {
        item: subject.item.clone(),
        status,
        in_flight: cx
            .input
            .in_flight
            .contains(&(subject.item.kind, subject.item.key.clone())),
        mark: subject.mark,
        changed: changes::changed(cx, subject).await?,
        waits_for: gating::waits_for(cx, subject),
        purpose: if subject.planned.is_some_and(|p| p.compliance) {
            RunPurpose::Compliance
        } else {
            RunPurpose::Other
        },
        component: cx
            .components
            .get(&subject.item.component)
            .cloned()
            .unwrap_or(ComponentStatus::Active),
        slicing: subject.planned.map_or(SlicingMode::Auto, |p| p.slicing),
        stories_left_out: subject.planned.is_some_and(|p| p.stories_left_out),
        intake: changes::intake(cx, subject, status).await?,
        runs: runs::of(cx, &subject.item).await?,
        pr: prs::of(cx, &subject.item).await?,
    })
}
