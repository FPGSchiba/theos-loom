//! R8 (audit side): the last 50 commits of the default branch are Conventional Commits.

use crate::audit::{AuditInput, AuditRule};
use crate::ports::BoxFuture;
use crate::report::{CouldNotJudge, RuleId, RuleResult};
use crate::rules::common::not_conventional;

/// How many commits of the default branch the audit looks at.
const RECENT: usize = 50;

/// R8 Conventional Commits.
pub struct Commits;

impl AuditRule for Commits {
    fn id(&self) -> RuleId {
        RuleId::R8
    }

    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult> {
        Box::pin(async move {
            let commits = match input.checkout.last_commits(&input.commit, RECENT).await {
                Ok(commits) => commits,
                Err(error) => {
                    return RuleResult::unjudged(
                        self.id(),
                        CouldNotJudge(format!("could not list the recent commits: {error}")),
                    );
                }
            };
            let reasons = commits.iter().filter_map(not_conventional).collect();
            RuleResult::fail(self.id(), reasons)
        })
    }
}
