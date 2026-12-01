//! R6 (contract side): no weakening rule of the base moves the forbidden way, no threshold moves
//! the weaker way, and no protected path changes without approval.

use super::r05_protected::unapproved_protected;
use crate::contract::{ContractInput, ContractRule};
use crate::report::{RuleId, RuleResult};
use crate::rules::common::short;
use crate::weakening::{RatchetDirection, RatchetOutcome};

/// R6 No weakening.
pub struct Weakening;

impl ContractRule for Weakening {
    fn id(&self) -> RuleId {
        RuleId::R6
    }

    fn check(&self, input: &ContractInput) -> RuleResult {
        let mut reasons = Vec::new();
        match &input.ratchets {
            Err(found) => reasons.extend(found.iter().map(|r| format!("at the base: {r}"))),
            Ok(outcomes) => reasons.extend(
                outcomes
                    .iter()
                    .filter(|o| o.weakened())
                    .filter_map(|o| ratchet_reason(o, input)),
            ),
        }
        reasons.extend(input.threshold_reasons.iter().cloned());
        reasons.extend(unapproved_protected(input));
        RuleResult::fail(self.id(), reasons)
    }
}

/// The reason of a weakened rule; `None` for a `no-fewer` rule the PR's approval allows.
fn ratchet_reason(outcome: &RatchetOutcome, input: &ContractInput) -> Option<String> {
    let lines = outcome
        .lines
        .iter()
        .map(|(path, line)| format!("{path} line {line}"))
        .collect::<Vec<_>>()
        .join(", ");
    let counts = format!(
        "`{}` ({}) matches {} times at the merge base and {} at the head",
        outcome.rule_id, outcome.message, outcome.base, outcome.head
    );
    match outcome.direction {
        RatchetDirection::NoMore => Some(format!("{counts}; added: {lines}")),
        RatchetDirection::NoFewer if input.approved => None,
        RatchetDirection::NoFewer => Some(format!(
            "{counts}; removed: {lines}; no approval of the head {} by Jann",
            short(&input.pr.head_sha)
        )),
    }
}
