//! The repository of a component: its URL and default branch from `component.toml`, and the
//! `owner/name` that `gh` takes and that a fault's place names.

use loom_plan::repo::PlanningRepo;
use loom_store::runs::RunRepo;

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

impl From<&RunRepo> for ComponentRepo {
    /// The repository a run of a component was made in.
    fn from(repo: &RunRepo) -> Self {
        Self {
            url: repo.url.clone(),
            default_branch: repo.default_branch.clone(),
            slug: repo.slug.clone(),
        }
    }
}

impl ComponentRepo {
    /// The repository of component `id` of `repo`.
    ///
    /// # Errors
    /// Why it has none.
    pub(crate) fn of(repo: &PlanningRepo, id: &str) -> Result<Self, String> {
        let settings = repo
            .components
            .iter()
            .find(|c| c.id == id)
            .ok_or_else(unknown)?
            .settings
            .as_ref()
            .ok_or("its component.toml is missing or unreadable")?;
        let url = settings.component.repo.clone();
        let slug = slug_of(&url).ok_or_else(|| format!("`{url}` names no owner and repository"))?;
        Ok(Self {
            url,
            default_branch: settings.component.default_branch.clone(),
            slug,
        })
    }
}

/// Why a component that the planning repo does not have has no repository.
pub(crate) fn unknown() -> String {
    "it is not in the planning repo".to_owned()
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
