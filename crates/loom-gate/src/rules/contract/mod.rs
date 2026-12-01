//! The rules the `loom-contract` check runs on a pull request (`docs/repo-contract.md`).
//!
//! One module per rule. A new rule is its module plus one line in [`CONTRACT_RULES`].

mod r04_ac_trace;
mod r05_protected;
mod r06_weakening;
mod r07_forbidden;
mod r08_commit_form;

use crate::contract::ContractRule;

/// Every contract rule, in rule order: the one place a rule is registered.
pub static CONTRACT_RULES: &[&dyn ContractRule] = &[
    &r04_ac_trace::AcTrace,
    &r05_protected::Protected,
    &r06_weakening::Weakening,
    &r07_forbidden::Forbidden,
    &r08_commit_form::CommitForm,
];
