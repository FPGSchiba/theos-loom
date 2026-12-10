//! `judge_local`: R4 and R8 of a pull request known only from a run's clone.

use std::collections::BTreeSet;

use loom_core::run::RunId;
use loom_gate::contract::{LocalPr, StoryCriterion, judge_local};
use loom_gate::ports::RunRecord;
use loom_gate::repo::CommitInfo;
use loom_gate::report::{RuleId, Verdict};

fn pr(tagged: &[&str]) -> LocalPr {
    let run = RunId::new();
    LocalPr {
        number: 1,
        title: "feat(cart): add items".into(),
        body: format!("Loom-Story: ED-1\nLoom-Run: {run}"),
        head_sha: "abcdef0123456789".into(),
        commits: vec![CommitInfo {
            sha: "abcdef0123456789".into(),
            message: format!("feat(cart): add items\n\nLoom-Story: ED-1\nLoom-Run: {run}"),
        }],
        run: RunRecord {
            story: "ED-1".into(),
            runs: vec![run],
        },
        criteria: vec![StoryCriterion {
            id: "ED-1.1".into(),
            text: "It adds".into(),
        }],
        tagged: tagged
            .iter()
            .map(|id| (*id).to_owned())
            .collect::<BTreeSet<_>>(),
    }
}

#[test]
fn judges_r4_and_r8_only() {
    let results = judge_local(pr(&["ED-1.1"]));
    let rules: Vec<RuleId> = results.iter().map(|r| r.rule).collect();
    assert_eq!(rules, [RuleId::R4, RuleId::R8]);
    assert!(
        results.iter().all(|r| r.verdict == Verdict::Pass),
        "{results:?}"
    );
}

#[test]
fn a_missing_tag_fails_r4() {
    let results = judge_local(pr(&[]));
    assert_eq!(results[0].verdict, Verdict::Fail);
    assert!(results[0].reasons.iter().any(|r| r.contains("ED-1.1")));
}

/// Documented behaviour: a tag naming an id outside the story is not flagged here; the contract
/// check on the pull request, which knows the project's criteria, judges it.
#[test]
fn a_tag_naming_an_id_outside_the_story_is_not_flagged() {
    let results = judge_local(pr(&["ED-1.1", "OTHER-9.9"]));
    assert_eq!(results[0].rule, RuleId::R4);
    assert_eq!(results[0].verdict, Verdict::Pass, "{:?}", results[0]);
}
