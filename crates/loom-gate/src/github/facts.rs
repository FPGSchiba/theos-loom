//! What the App reads: a repository's settings, the protection of a branch, the check runs on a
//! commit, a pull request.
//!
//! Each answer is read into the few fields Loom needs, so a field GitHub adds or drops elsewhere
//! in a response never breaks a read.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::app::AppClient;
use super::protection::{self, Classic, Rule, Ruleset, RulesetBypass};
use crate::ports::{
    CheckRunFact, GithubError, GithubFacts, Protection, PullRequestFacts, RepoSettings,
};
use crate::repo::RepoId;

/// The most GitHub lists per page.
const PER_PAGE: u8 = 100;

/// A page of a list.
#[derive(Serialize)]
struct Page {
    per_page: u8,
    page: u32,
}

/// A page of check runs, every run and not only the latest of each name.
#[derive(Serialize)]
struct RunsPage {
    per_page: u8,
    page: u32,
    filter: &'static str,
}

#[derive(Deserialize)]
struct Settings {
    #[serde(default)]
    allow_squash_merge: bool,
    #[serde(default)]
    allow_merge_commit: bool,
    #[serde(default)]
    allow_rebase_merge: bool,
}

#[derive(Deserialize)]
struct Runs {
    total_count: u64,
    check_runs: Vec<Run>,
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    name: String,
    status: String,
    #[serde(default)]
    conclusion: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default)]
    app: Option<RunApp>,
}

#[derive(Deserialize)]
struct RunApp {
    id: u64,
}

#[derive(Deserialize)]
struct Pull {
    number: u64,
    title: String,
    #[serde(default)]
    body: Option<String>,
    base: Ref,
    head: Ref,
}

#[derive(Deserialize)]
struct Ref {
    #[serde(rename = "ref")]
    name: String,
    sha: String,
}

impl AppClient {
    /// The facts of `repo` the audit reads: its settings, the protection of `branch` and the
    /// check runs on `head_sha`.
    pub(super) async fn read_repo_facts(
        &self,
        repo: &RepoId,
        branch: &str,
        head_sha: &str,
    ) -> Result<GithubFacts, GithubError> {
        let settings = self.settings(repo).await?;
        let protection = self.protection(repo, branch).await?;
        let check_runs = self.check_runs(repo, head_sha).await?;
        Ok(GithubFacts {
            settings,
            protection,
            check_runs,
        })
    }

    /// Pull request `number` of `repo`.
    pub(super) async fn read_pull_request(
        &self,
        repo: &RepoId,
        number: u64,
    ) -> Result<PullRequestFacts, GithubError> {
        let route = format!("/repos/{}/{}/pulls/{number}", repo.owner, repo.name);
        let pull: Pull = self.get_json(repo, &route, &()).await?;
        Ok(PullRequestFacts {
            number: pull.number,
            title: pull.title,
            body: pull.body.unwrap_or_default(),
            base_ref: pull.base.name,
            base_sha: pull.base.sha,
            head_sha: pull.head.sha,
        })
    }

    async fn settings(&self, repo: &RepoId) -> Result<RepoSettings, GithubError> {
        let route = format!("/repos/{}/{}", repo.owner, repo.name);
        let settings: Settings = self.get_json(repo, &route, &()).await?;
        Ok(RepoSettings {
            allow_squash_merge: settings.allow_squash_merge,
            allow_merge_commit: settings.allow_merge_commit,
            allow_rebase_merge: settings.allow_rebase_merge,
        })
    }

    /// The rules in force on `branch`, the bypass actors of their rulesets, and its classic
    /// protection, merged.
    async fn protection(&self, repo: &RepoId, branch: &str) -> Result<Protection, GithubError> {
        let rules = self.rules(repo, branch).await?;
        let bypass = self.ruleset_bypass(repo, &rules).await?;
        let route = format!(
            "/repos/{}/{}/branches/{branch}/protection",
            repo.owner, repo.name
        );
        let classic: Option<Classic> = self.get_optional(repo, &route).await?;
        Ok(protection::merge(&rules, bypass, classic.as_ref()))
    }

    /// Every rule in force on `branch`, from every ruleset that targets it.
    async fn rules(&self, repo: &RepoId, branch: &str) -> Result<Vec<Rule>, GithubError> {
        let route = format!(
            "/repos/{}/{}/rules/branches/{branch}",
            repo.owner, repo.name
        );
        let mut rules = Vec::new();
        for page in 1.. {
            let params = Page {
                per_page: PER_PAGE,
                page,
            };
            let batch: Vec<Rule> = self.get_json(repo, &route, &params).await?;
            let last = batch.len() < usize::from(PER_PAGE);
            rules.extend(batch);
            if last {
                break;
            }
        }
        Ok(rules)
    }

    /// What the rulesets the `rules` come from say about bypassing them.
    ///
    /// GitHub shows a ruleset's bypass actors only to callers that may edit it; a ruleset that
    /// hides them is named in `hidden`, and the protection counts as one that can be bypassed.
    async fn ruleset_bypass(
        &self,
        repo: &RepoId,
        rules: &[Rule],
    ) -> Result<RulesetBypass, GithubError> {
        let ids: BTreeSet<u64> = rules.iter().filter_map(|r| r.ruleset_id).collect();
        let mut bypass = RulesetBypass::default();
        for id in ids {
            let route = format!("/repos/{}/{}/rulesets/{id}", repo.owner, repo.name);
            let ruleset: Ruleset = self.get_json(repo, &route, &()).await?;
            if let Some(actors) = ruleset.bypass_actors {
                bypass.visible |= !actors.is_empty();
            } else {
                let name = ruleset.name.unwrap_or_else(|| id.to_string());
                tracing::warn!(%repo, ruleset = %name, "GitHub does not show this ruleset's bypass actors to the Loom App; it counts as bypassable");
                bypass.hidden.push(name);
            }
        }
        Ok(bypass)
    }

    /// Every check run on `head_sha`, oldest first: by id, which GitHub hands out rising (a run's
    /// start time is whatever its poster set).
    async fn check_runs(
        &self,
        repo: &RepoId,
        head_sha: &str,
    ) -> Result<Vec<CheckRunFact>, GithubError> {
        let route = format!(
            "/repos/{}/{}/commits/{head_sha}/check-runs",
            repo.owner, repo.name
        );
        let mut runs: Vec<Run> = Vec::new();
        for page in 1.. {
            let params = RunsPage {
                per_page: PER_PAGE,
                page,
                filter: "all",
            };
            let batch: Runs = self.get_json(repo, &route, &params).await?;
            let empty = batch.check_runs.is_empty();
            runs.extend(batch.check_runs);
            if empty || runs.len() as u64 >= batch.total_count {
                break;
            }
        }
        runs.sort_by_key(|run| run.id);
        Ok(runs
            .into_iter()
            .map(|run| CheckRunFact {
                name: run.name,
                status: run.status,
                conclusion: run.conclusion,
                app_id: run.app.map(|app| app.id),
                url: run.html_url.or(run.url).unwrap_or_default(),
            })
            .collect())
    }
}
