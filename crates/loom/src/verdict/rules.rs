//! P06's R4 and R8 on the run's clone, through `loom_gate::contract::judge_local`.
//!
//! The clone gives the branch's commits (merge commits left out, decision 0041) and the criteria
//! tagged at `HEAD`; the pull request gives title and body; the brief gives the story, its
//! criteria and the story's runs. The rules themselves are P06's.

use std::collections::BTreeSet;
use std::path::Path;

use loom_core::kit::Brief;
use loom_gate::GateError;
use loom_gate::contract::{LocalPr, StoryCriterion, head_tag_ids, judge_local};
use loom_gate::ports::RunRecord;
use loom_gate::repo::{Checkout, CommitInfo};
use loom_gate::report::{RuleId, RuleResult, Verdict};
use loom_run::check::CheckError;

use super::pr::PrFacts;
use super::report::{Check, Finding};

/// What the clone says of the branch: its head, its commits since the merge base with
/// `origin/<base>` (no merges) and the criterion ids tagged at the head.
async fn clone_facts(
    work: &Path,
    base: &str,
) -> Result<(String, Vec<CommitInfo>, BTreeSet<String>), GateError> {
    let clone = Checkout::at(work);
    let head = clone.resolve("HEAD").await?;
    let merge_base = clone.merge_base("HEAD", &format!("origin/{base}")).await?;
    let commits = clone.commits(&merge_base, &head).await?;
    let tagged = head_tag_ids(&clone, &head).await?;
    Ok((head, commits, tagged))
}

/// The findings of R4 and R8 for the pull request `pr` of the branch in `work`.
pub(super) async fn findings(
    brief: &Brief,
    work: &Path,
    pr: &PrFacts,
) -> Result<Vec<Finding>, CheckError> {
    let story = brief
        .story
        .as_ref()
        .ok_or(CheckError::MissingField { field: "story" })?;
    let (head, commits, tagged) = clone_facts(work, &pr.base)
        .await
        .map_err(|e| CheckError::Git(e.to_string()))?;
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
    Ok(results.iter().flat_map(of_result).collect())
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
