//! R8 (audit side): the last 50 commits of the default branch are Conventional Commits.

use git_conventional::Commit;

use crate::audit::{AuditInput, AuditRule};
use crate::ports::BoxFuture;
use crate::report::{RuleId, RuleResult};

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
                    return RuleResult::fail(
                        self.id(),
                        vec![format!("could not list the recent commits: {error}")],
                    );
                }
            };
            let reasons = commits
                .iter()
                .filter_map(|commit| {
                    let error = Commit::parse(&commit.message).err()?;
                    let subject = commit.message.lines().next().unwrap_or_default();
                    Some(format!(
                        "commit {} \"{subject}\" is not a Conventional Commit: {error}",
                        commit.sha.get(..7).unwrap_or(&commit.sha)
                    ))
                })
                .collect();
            RuleResult::fail(self.id(), reasons)
        })
    }
}
