//! Where the steps find a component's repository.

use loom_core::decider::BoxFuture;

use super::StepError;
use crate::poll::PlanningClone;

pub use crate::component_repo::ComponentRepo;

/// Finds the repository of a component.
pub trait ComponentRepos: Send + Sync {
    /// The repository of `component`.
    fn find<'a>(&'a self, component: &'a str) -> BoxFuture<'a, Result<ComponentRepo, StepError>>;
}

/// The repositories as the planning repo's `component.toml` files name them, read from the
/// poller's clone.
#[derive(Debug, Clone)]
pub struct PlanningRepos {
    clone: PlanningClone,
}

impl PlanningRepos {
    /// Reads components from the planning clone `clone`.
    #[must_use]
    pub fn new(clone: PlanningClone) -> Self {
        Self { clone }
    }
}

impl ComponentRepos for PlanningRepos {
    fn find<'a>(&'a self, component: &'a str) -> BoxFuture<'a, Result<ComponentRepo, StepError>> {
        Box::pin(async move {
            let id = component.to_owned();
            self.clone
                .with(move |clone| read_component(clone, &id))
                .await
                .map_err(|e| StepError::Plan(e.to_string()))?
        })
    }
}

fn read_component(clone: &std::path::Path, id: &str) -> Result<ComponentRepo, StepError> {
    let repo = loom_plan::read(clone).map_err(|e| StepError::Plan(e.to_string()))?;
    ComponentRepo::of(&repo, id).map_err(|reason| StepError::Component {
        component: id.to_owned(),
        reason,
    })
}
