//! Which repository `loom audit` and `loom contract` look at, and how they get its clone.
//!
//! With `--plan` the argument is a component id: its repository and default branch come from the
//! planning repo's `component.toml`. Without, it is `owner/name`, cloned from GitHub, and the
//! default branch is the one the clone's `HEAD` names (what GitHub gave as the default branch
//! when the clone was made).

use std::collections::BTreeSet;
use std::path::Path;

use anyhow::{Context, Result, anyhow};
use loom_gate::audit::PlanContext;
use loom_gate::repo::{Checkout, RepoId};
use loom_plan::PlanningRepo;

use crate::gate_deps::Deps;

/// The repository a command works on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The repository on GitHub.
    pub repo: RepoId,
    /// Where to clone it from.
    pub url: String,
    /// The component's id, when there is a planning repo.
    pub component: Option<String>,
    /// The default branch the planning repo names, when there is one.
    pub branch: Option<String>,
}

/// Reads the planning repo at `path`, if one was given.
///
/// # Errors
/// The folder can't be read as a planning repo.
pub fn read_plan(path: Option<&Path>) -> Result<Option<PlanningRepo>> {
    path.map(|p| {
        loom_plan::read(p).with_context(|| format!("cannot read the planning repo {}", p.display()))
    })
    .transpose()
}

/// The repository `arg` names: a component of `plan` when there is one, else `owner/name`.
///
/// # Errors
/// The component is not in the plan, has no readable `component.toml`, or names no GitHub
/// repository; or `arg` is not `owner/name`.
pub fn resolve(arg: &str, plan: Option<&PlanningRepo>) -> Result<Target> {
    let Some(plan) = plan else {
        let repo: RepoId = arg.parse()?;
        return Ok(Target {
            url: format!("https://github.com/{repo}.git"),
            repo,
            component: None,
            branch: None,
        });
    };
    let component = plan
        .components
        .iter()
        .find(|c| c.id == arg)
        .ok_or_else(|| anyhow!("the component `{arg}` is not in the planning repo"))?;
    let settings = &component
        .settings
        .as_ref()
        .ok_or_else(|| anyhow!("the component `{arg}` has no readable component.toml"))?
        .component;
    let repo: RepoId = settings
        .repo
        .parse()
        .with_context(|| format!("the repository of the component `{arg}`"))?;
    Ok(Target {
        repo,
        url: settings.repo.clone(),
        component: Some(component.id.clone()),
        branch: Some(settings.default_branch.clone()),
    })
}

/// The clone of `target`, opened or made under the data folder, with every branch brought up to
/// date. Branches are fetched into `refs/heads/` of the bare clone, so a branch name resolves to
/// the remote's head.
///
/// # Errors
/// git can't clone or fetch.
pub async fn open(target: &Target, deps: &Deps) -> Result<Checkout> {
    let checkout = clone_of(target, deps).await?;
    checkout.fetch(&["+refs/heads/*:refs/heads/*"]).await?;
    Ok(checkout)
}

/// The clone of `target`, opened or made under the data folder, as it is: not fetched. A
/// component's clone is its own; without a planning repo the clone is the repository's.
///
/// # Errors
/// git can't clone.
pub async fn clone_of(target: &Target, deps: &Deps) -> Result<Checkout> {
    let url = deps.clone_url.as_deref().unwrap_or(&target.url);
    Ok(match &target.component {
        Some(component) => {
            Checkout::open_or_clone(&deps.data_dir, component, url, &deps.git_auth).await?
        }
        None => {
            Checkout::open_or_clone_repo(&deps.data_dir, &target.repo, url, &deps.git_auth).await?
        }
    })
}

/// The default branch: the plan's, else the branch the clone's `HEAD` names.
///
/// # Errors
/// The clone's `HEAD` names no branch.
pub async fn default_branch(target: &Target, checkout: &Checkout) -> Result<String> {
    if let Some(branch) = &target.branch {
        return Ok(branch.clone());
    }
    // The whole name: git shortens it to `heads/<name>` when a tag has the branch's.
    let head = loom_run::git::run_str(Some(checkout.path()), &["symbolic-ref", "HEAD"])
        .await
        .context("cannot tell the default branch from the clone's HEAD")?;
    Ok(head.strip_prefix("refs/heads/").unwrap_or(&head).to_owned())
}

/// The project id of `plan`, from its `loom.toml`; `None` when that is not readable.
#[must_use]
pub fn project_of(plan: &PlanningRepo) -> Option<String> {
    plan.settings.as_ref().map(|s| s.project.id.clone())
}

/// Whether a command reads R4's merged stories from the state store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergedStoriesNeed {
    /// The audit: every criterion of a merged story needs a tag.
    Read,
    /// The contract: its R4 reads the PR's story only; the set stays empty.
    NotNeeded,
}

/// What R4 and R7 need of the planning repo, with the merged stories from `deps` when `need`
/// says so.
///
/// # Errors
/// The plan has no readable `loom.toml`, or the merged stories can't be read (among them: no
/// state store is configured).
pub async fn plan_context<'a>(
    plan: Option<&'a PlanningRepo>,
    target: &Target,
    deps: &Deps,
    need: MergedStoriesNeed,
) -> Result<Option<PlanContext<'a>>> {
    let (Some(repo), Some(component)) = (plan, &target.component) else {
        return Ok(None);
    };
    let project =
        project_of(repo).ok_or_else(|| anyhow!("the planning repo has no readable loom.toml"))?;
    let merged_stories = match need {
        MergedStoriesNeed::Read => deps.merged.merged(&project, component).await?,
        MergedStoriesNeed::NotNeeded => BTreeSet::new(),
    };
    Ok(Some(PlanContext {
        repo,
        component: component.clone(),
        merged_stories,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-06.2
    #[test]
    fn a_plain_argument_is_owner_slash_name() -> Result<()> {
        let target = resolve("acme/pass", None)?;
        assert_eq!(target.url, "https://github.com/acme/pass.git");
        assert_eq!(target.component, None);
        assert!(resolve("pass", None).is_err());
        Ok(())
    }
}
