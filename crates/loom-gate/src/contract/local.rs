//! R4 and R8 of one pull request that is known only from a run's clone, not from GitHub.
//!
//! The contract check gathers a [`ContractInput`] from GitHub and a checkout ([`super::build_input`]).
//! A run's verdict judges the same two rules from what the clone has (the branch's commits, the
//! PR's title and body, the criteria of the brief, the tags at the head) without GitHub's facts or
//! the App. [`judge_local`] makes the one input for that and runs the registered rules, so both
//! checks share one source per rule.

use std::collections::BTreeSet;

use crate::config::{ChecksToml, LoomFiles, ProtectedToml, WeakeningConfig};
use crate::contract::{CONTRACT_RULES, ContractInput, PlanFacts, StoryCriterion};
use crate::ports::{PullRequestFacts, RunRecord};
use crate::repo::{CommitInfo, RepoId};
use crate::report::{RuleId, RuleResult};

/// What a run's clone knows of its pull request.
#[derive(Debug, Clone)]
pub struct LocalPr {
    /// The pull request's number.
    pub number: u64,
    /// Its title.
    pub title: String,
    /// Its body.
    pub body: String,
    /// Its head commit.
    pub head_sha: String,
    /// The branch's commits since the merge base, oldest first, without merge commits (0041).
    pub commits: Vec<CommitInfo>,
    /// The story and the runs that worked on it (decision 0042).
    pub run: RunRecord,
    /// The criteria of the story.
    pub criteria: Vec<StoryCriterion>,
    /// Every criterion id tagged in the tracked files at the head.
    pub tagged: BTreeSet<String>,
}

/// The rules [`judge_local`] runs.
const LOCAL_RULES: [RuleId; 2] = [RuleId::R4, RuleId::R8];

/// Runs R4 and R8, the registered contract rules, on `pr`, in rule order.
///
/// A tag naming an id outside the project is not looked for here: the run has no project-wide
/// criteria list, and the contract check on the pull request judges it.
#[must_use]
pub fn judge_local(pr: LocalPr) -> Vec<RuleResult> {
    let ids = pr.criteria.iter().map(|c| c.id.clone()).collect();
    let input = ContractInput {
        repo: RepoId {
            owner: "local".to_owned(),
            name: "clone".to_owned(),
        },
        pr: PullRequestFacts {
            number: pr.number,
            title: pr.title,
            body: pr.body,
            base_ref: String::new(),
            base_sha: String::new(),
            head_sha: pr.head_sha,
        },
        merge_base: String::new(),
        changes: Vec::new(),
        commits: pr.commits,
        base_loom: LoomFiles {
            checks: ChecksToml::parse(""),
            protected: ProtectedToml::parse("protected = []"),
            weakening: Ok(WeakeningConfig::default()),
        },
        run: Some(pr.run),
        plan: Some(PlanFacts {
            project_criteria: ids,
            story_criteria: Some(Ok(pr.criteria)),
            forbidden: Ok(Vec::new()),
        }),
        approved: false,
        ratchets: Ok(Vec::new()),
        threshold_reasons: Vec::new(),
        protected_touched: Vec::new(),
        head_tag_ids: pr.tagged,
        changed_file_tags: Vec::new(),
    };
    CONTRACT_RULES
        .iter()
        .filter(|rule| LOCAL_RULES.contains(&rule.id()))
        .map(|rule| rule.check(&input))
        .collect()
}
