//! Where a component's repository is: its URL and default branch from `component.toml`, and the
//! `owner/name` that `gh` takes.

use std::path::PathBuf;

use loom_core::decider::BoxFuture;

use super::StepError;

/// A component's repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentRepo {
    /// The URL runs clone from and push to.
    pub url: String,
    /// The branch stories start from.
    pub default_branch: String,
    /// `owner/name`, the form `gh --repo` takes.
    pub slug: String,
}

/// Finds the repository of a component.
pub trait ComponentRepos: Send + Sync {
    /// The repository of `component`.
    fn find<'a>(&'a self, component: &'a str) -> BoxFuture<'a, Result<ComponentRepo, StepError>>;
}

/// The repositories as the planning repo's `component.toml` files name them, read from the
/// poller's clone.
#[derive(Debug, Clone)]
pub struct PlanningRepos {
    clone: PathBuf,
}

impl PlanningRepos {
    /// Reads components from the planning clone at `clone`.
    #[must_use]
    pub fn new(clone: PathBuf) -> Self {
        Self { clone }
    }
}

impl ComponentRepos for PlanningRepos {
    fn find<'a>(&'a self, component: &'a str) -> BoxFuture<'a, Result<ComponentRepo, StepError>> {
        Box::pin(async move {
            let clone = self.clone.clone();
            let id = component.to_owned();
            tokio::task::spawn_blocking(move || read_component(&clone, &id))
                .await
                .map_err(|e| StepError::Plan(e.to_string()))?
        })
    }
}

fn read_component(clone: &std::path::Path, id: &str) -> Result<ComponentRepo, StepError> {
    let bad = |reason: String| StepError::Component {
        component: id.to_owned(),
        reason,
    };
    let repo = loom_plan::read(clone).map_err(|e| StepError::Plan(e.to_string()))?;
    let settings = repo
        .components
        .iter()
        .find(|c| c.id == id)
        .ok_or_else(|| bad("it is not in the planning repo".to_owned()))?
        .settings
        .as_ref()
        .ok_or_else(|| bad("its component.toml is missing or unreadable".to_owned()))?;
    let url = settings.component.repo.clone();
    let slug =
        slug_of(&url).ok_or_else(|| bad(format!("`{url}` names no owner and repository")))?;
    Ok(ComponentRepo {
        url,
        default_branch: settings.component.default_branch.clone(),
        slug,
    })
}

/// `owner/name` of a repository URL such as `git@github.com:o/r.git` or
/// `https://github.com/o/r`; `None` when it has fewer than two path segments.
pub(crate) fn slug_of(url: &str) -> Option<String> {
    let path = url.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.rsplit(['/', ':']).filter(|p| !p.is_empty());
    let name = parts.next()?;
    let owner = parts.next()?;
    Some(format!("{owner}/{name}"))
}

#[cfg(test)]
mod tests {
    use super::slug_of;

    #[test]
    fn the_slug_is_the_last_two_segments() {
        assert_eq!(slug_of("git@github.com:o/r.git").as_deref(), Some("o/r"));
        assert_eq!(slug_of("https://github.com/o/r/").as_deref(), Some("o/r"));
        assert_eq!(slug_of("https://github.com/o/r").as_deref(), Some("o/r"));
        assert_eq!(slug_of("r.git"), None);
    }
}
