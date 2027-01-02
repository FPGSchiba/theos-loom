//! What the steps need, in one place: the stores, the driver, `gh`, the decider, and the settings
//! of the loop. The server builds one [`StepDeps`] and hands it to [`super::execute`].

use std::sync::Arc;
use std::time::Duration;

use loom_core::decider::Decider;
use loom_core::kit::Role;
use loom_core::run::RunId;
use loom_run::caps::Caps;
use loom_run::config::KitRef;
use loom_store::runs::RunRow;
use serde::Deserialize;

use super::StepError;
use super::driver_port::RunDriver;
use super::remote::Remote;
use super::repos::ComponentRepos;
use crate::facts::Stores;
use crate::github::Gh;
use crate::poll::Poller;

/// The caps of each role's runs (R-r).
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RoleCaps {
    /// The refiner's.
    pub refiner: Caps,
    /// The implementer's.
    pub implementer: Caps,
    /// The slicer's.
    pub slicer: Caps,
}

impl RoleCaps {
    /// The caps of `role`.
    #[must_use]
    pub fn of(&self, role: Role) -> Caps {
        match role {
            Role::Refiner => self.refiner,
            Role::Implementer => self.implementer,
            Role::Slicer => self.slicer,
        }
    }
}

/// The name and address Loom's own commits are made under (it works under Jann's identity).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    /// The author and committer name.
    pub name: String,
    /// The author and committer address.
    pub email: String,
}

/// How long the decider may take to say that it is there.
pub const ANSWER_LIMIT: Duration = Duration::from_mins(1);

/// The values of the loop's configuration that steps read.
#[derive(Debug, Clone)]
pub struct StepSettings {
    /// The pinned workflow kit every run gets.
    pub kit: KitRef,
    /// The caps per role.
    pub caps: RoleCaps,
    /// The model of the runs, or the CLI's default.
    pub model: Option<String>,
    /// Who Loom's own commits are by; `None` leaves it to git's configuration.
    pub identity: Option<Identity>,
    /// How long the decider may take to say that it is there: [`ANSWER_LIMIT`], but in tests.
    pub answer_limit: Duration,
}

/// Everything a step reaches. Cloning it clones handles, not the things behind them.
#[derive(Clone)]
pub struct StepDeps {
    /// The project.
    pub project: String,
    /// The planning repo as `owner/name`: where slicing pull requests are.
    pub planning_repo: String,
    /// The poller of the planning repo: its clone is what runs copy from and its remote is where
    /// slicing branches go.
    pub poller: Arc<Poller>,
    /// The stores.
    pub stores: Stores,
    /// The run driver.
    pub driver: Arc<dyn RunDriver>,
    /// The `gh` client of the component repositories, on the workers' GitHub token.
    pub gh: Gh,
    /// The `gh` client of the planning repo (slicing pull requests), on the planning token.
    pub planning_gh: Gh,
    /// The decider.
    pub decider: Arc<dyn Decider>,
    /// Where components' repositories are.
    pub repos: Arc<dyn ComponentRepos>,
    /// How Loom signs in to the component repositories when it pushes a story branch.
    pub component_remote: Remote,
    /// How Loom signs in to the planning repo when it pushes a slicing branch.
    pub planning_remote: Remote,
    /// The loop's settings.
    pub settings: StepSettings,
}

impl StepDeps {
    /// The record of `run`.
    ///
    /// # Errors
    /// [`StepError::Run`] when it has none; [`StepError::Store`] when the database fails.
    pub(super) async fn record(&self, run: RunId) -> Result<RunRow, StepError> {
        self.stores
            .runs
            .get(run)
            .await?
            .ok_or_else(|| StepError::Run {
                run,
                reason: "it has no record".to_owned(),
            })
    }

    /// The `gh` client for `repo` (`owner/name`): the planning token's for the planning repo, the
    /// workers' token's for every other.
    #[must_use]
    pub fn gh_for(&self, repo: &str) -> &Gh {
        if repo == self.planning_repo {
            &self.planning_gh
        } else {
            &self.gh
        }
    }
}

impl std::fmt::Debug for StepDeps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StepDeps")
            .field("project", &self.project)
            .field("planning_repo", &self.planning_repo)
            .finish_non_exhaustive()
    }
}
