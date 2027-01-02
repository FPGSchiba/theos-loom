//! The `loom-contract` check of a pull request: rules R4–R8 (`docs/repo-contract.md`).
//!
//! [`build_input`] is the one place a [`ContractInput`] is made; [`evaluate`] runs the rules
//! registered in [`CONTRACT_RULES`] (they live in [`crate::rules::contract`]) on it, and [`post`]
//! sends the report as the check run `loom-contract` through Loom's GitHub App.

mod input;
mod local;
mod post;
mod summary;

use crate::report::{Report, RuleId, RuleResult};

pub use crate::plan_criteria::StoryCriterion;
pub use crate::rules::contract::CONTRACT_RULES;
pub use input::{ContractInput, PlanFacts, build_input, head_tag_ids};
pub use local::{LocalPr, judge_local};
pub use post::{CHECK_NAME, post, to_check_run};
pub use summary::{SUMMARY_CAP, cap_summary};

/// One contract rule. Rules only read the input, which holds everything they judge.
pub trait ContractRule: Send + Sync {
    /// The rule.
    fn id(&self) -> RuleId;

    /// Judges the pull request.
    fn check(&self, input: &ContractInput) -> RuleResult;
}

/// Runs every registered contract rule and gathers the results in rule order.
#[must_use]
pub fn evaluate(input: &ContractInput) -> Report {
    Report::new(
        CONTRACT_RULES
            .iter()
            .map(|rule| rule.check(input))
            .collect(),
    )
}
