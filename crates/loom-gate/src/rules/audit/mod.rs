//! The rules the nightly audit and `loom audit` run on a default branch (`docs/repo-contract.md`).
//!
//! One module per rule. A new rule is its module plus one line in [`AUDIT_RULES`].

mod r01_readme;
mod r02_declared_checks;
mod r03_required_checks;
mod r04_ac_trace;
mod r05_protected;
mod r06_weakening;
mod r07_forbidden;
mod r08_commits;
mod r09_reproducible;
mod r10_secrets;
mod r11_main_green;
mod r12_hardware;

use crate::audit::AuditRule;

/// Every audit rule, in rule order: the one place a rule is registered.
pub static AUDIT_RULES: &[&dyn AuditRule] = &[
    &r01_readme::Readme,
    &r02_declared_checks::DeclaredChecks,
    &r03_required_checks::RequiredChecks,
    &r04_ac_trace::AcTrace,
    &r05_protected::Protected,
    &r06_weakening::Weakening,
    &r07_forbidden::Forbidden,
    &r08_commits::Commits,
    &r09_reproducible::Reproducible,
    &r10_secrets::Secrets,
    &r11_main_green::MainGreen,
    &r12_hardware::HardwareBound,
];
