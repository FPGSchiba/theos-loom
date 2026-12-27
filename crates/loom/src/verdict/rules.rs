//! P06's R4 and R8 on a repository, through `loom_gate::contract::judge_local`.
//!
//! The repository gives the branch's commits (merge commits left out, decision 0041) and the
//! criteria tagged at its head; the pull request gives title and body; the brief gives the story,
//! its criteria and the story's runs. The rules themselves are P06's.
//!
//! Which repository, and which names its head and base go by, is a [`RulesRepo`]: on Loom's side
//! the inspection repository with the run's `refs/runs/<id>/head` and
//! `refs/runs/<id>/base` (the default branch), never the worker's clone (decision 0058); inside the container
//! (`loom kit check`) the clone with `HEAD` and `origin/<base>`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use loom_core::kit::Brief;
use loom_core::run::RunId;
use loom_gate::GateError;
use loom_gate::contract::{LocalPr, StoryCriterion, head_tag_ids, judge_local};
use loom_gate::ports::RunRecord;
use loom_gate::repo::{Checkout, CommitInfo};
use loom_gate::report::{RuleId, RuleResult, Verdict};
use loom_run::check::CheckError;

use super::pr::PrFacts;
use super::report::{Check, Finding};

/// The repository R4 and R8 read, and the names of the branch's head and of the base branch in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RulesRepo {
    dir: PathBuf,
    head: String,
    base: Base,
}

/// The branch a pull request must go into, and what it is called in the repository.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Base {
    /// The pull request's own base, as the clone's `origin/<base>`: the container does not know the
    /// repository's default branch.
    OfThePullRequest,
    /// This branch, held by this ref.
    Fixed { branch: String, reference: String },
}

impl RulesRepo {
    /// A worker's clone at `work`, read inside the container: `HEAD` and `origin/<base>`.
    #[must_use]
    pub fn clone_at(work: &Path) -> Self {
        Self {
            dir: work.to_owned(),
            head: "HEAD".to_owned(),
            base: Base::OfThePullRequest,
        }
    }

    /// Loom's inspection repository at `dir`, with the refs of `run`'s capture:
    /// `refs/runs/<run>/head` and `refs/runs/<run>/base`, the repository's default branch
    /// `default_branch` as it was on GitHub at the verdict. A pull request into any other branch is
    /// a finding, and never decides which commits are judged.
    #[must_use]
    pub fn inspection(dir: &Path, run: RunId, default_branch: &str) -> Self {
        Self {
            dir: dir.to_owned(),
            head: crate::inspect::head_ref(run),
            base: Base::Fixed {
                branch: default_branch.to_owned(),
                reference: crate::inspect::base_ref(run),
            },
        }
    }
}

/// What the repository says of the branch: its head, its commits since the merge base with the
/// base branch (no merges) and the criterion ids tagged at the head.
async fn facts(
    repo: &RulesRepo,
    base: &str,
) -> Result<(String, Vec<CommitInfo>, BTreeSet<String>), GateError> {
    let checkout = Checkout::at(&repo.dir);
    let head = checkout.resolve(&repo.head).await?;
    let merge_base = checkout.merge_base(&repo.head, base).await?;
    let commits = checkout.commits(&merge_base, &head).await?;
    let tagged = head_tag_ids(&checkout, &head).await?;
    Ok((head, commits, tagged))
}

/// The findings of R4 and R8 for the pull request `pr` of the branch in `repo`.
pub(super) async fn findings(
    brief: &Brief,
    repo: &RulesRepo,
    pr: &PrFacts,
) -> Result<Vec<Finding>, CheckError> {
    let story = brief
        .story
        .as_ref()
        .ok_or(CheckError::MissingField { field: "story" })?;
    let mut found = Vec::new();
    let base = match &repo.base {
        Base::OfThePullRequest => format!("refs/remotes/origin/{}", pr.base),
        Base::Fixed { branch, reference } => {
            if pr.base != *branch {
                found.push(Finding::new(
                    Check::Role,
                    format!(
                        "the pull request goes into `{}`, not into the default branch `{branch}`",
                        pr.base
                    ),
                ));
            }
            reference.clone()
        }
    };
    let (head, commits, tagged) = facts(repo, &base).await.map_err(|e| match e {
        GateError::TooLarge(why) => CheckError::TooLarge(why),
        other => CheckError::Git(other.to_string()),
    })?;
    // The run is judged by its own head; what is reviewed and merged is the pull request's.
    if pr.head != head {
        found.push(Finding::new(
            Check::Role,
            format!(
                "the head of pull request #{} is {}, not the branch's commit {head}: push the \
                 branch the pull request is from",
                pr.number, pr.head
            ),
        ));
    }
    let results = judge_local(LocalPr {
        number: pr.number,
        title: pr.title.clone(),
        body: pr.body.clone(),
        head_sha: head,
        commits,
        run: RunRecord {
            story: story.key.clone(),
            runs: brief.story_runs.clone(),
        },
        criteria: story
            .criteria
            .iter()
            .map(|c| StoryCriterion {
                id: c.id.clone(),
                text: c.text.lines().next().unwrap_or_default().to_owned(),
            })
            .collect(),
        tagged,
    });
    found.extend(results.iter().flat_map(of_result));
    Ok(found)
}

fn of_result(result: &RuleResult) -> Vec<Finding> {
    let check = match result.rule {
        RuleId::R4 => Check::R4,
        _ => Check::R8,
    };
    if result.verdict != Verdict::Fail {
        return Vec::new();
    }
    result
        .shown_reasons()
        .map(|what| Finding::new(check, what))
        .collect()
}
