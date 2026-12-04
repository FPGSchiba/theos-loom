//! R5 (contract side): a protected path or table changes only with Jann's approval of the head.

use crate::contract::{ContractInput, ContractRule};
use crate::report::{RuleId, RuleResult};
use crate::rules::common::short;

/// R5 Protected paths.
pub struct Protected;

impl ContractRule for Protected {
    fn id(&self) -> RuleId {
        RuleId::R5
    }

    fn check(&self, input: &ContractInput) -> RuleResult {
        if let Err(error) = &input.base_loom.protected {
            return RuleResult::fail(self.id(), vec![format!("at the base: {error}")]);
        }
        RuleResult::fail(self.id(), unapproved_protected(input))
    }
}

/// One reason per protected path or table the PR changes, unless Jann approved its head. R6
/// fails with these reasons too.
pub(super) fn unapproved_protected(input: &ContractInput) -> Vec<String> {
    if input.approved {
        return Vec::new();
    }
    input
        .protected_touched
        .iter()
        .map(|path| {
            format!(
                "`{path}` is protected and the pull request changes it without Jann's approval of its head {}",
                short(&input.pr.head_sha)
            )
        })
        .collect()
}
