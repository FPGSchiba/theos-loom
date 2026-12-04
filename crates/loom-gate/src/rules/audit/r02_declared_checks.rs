//! R2: `.loom/checks.toml` lists every check, and CI runs each of them.

use std::collections::BTreeSet;

use crate::audit::{AuditInput, AuditRule};
use crate::config::{CHECKS_FILE, ChecksToml};
use crate::ports::BoxFuture;
use crate::report::{RuleId, RuleResult};

/// The checks Loom itself posts; no declared check may take their names.
const LOOM_CHECKS: [&str; 3] = ["loom-contract", "loom-review", "loom-approval"];

/// R2 Declared checks.
pub struct DeclaredChecks;

impl AuditRule for DeclaredChecks {
    fn id(&self) -> RuleId {
        RuleId::R2
    }

    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult> {
        Box::pin(async move {
            let checks = match &input.loom.checks {
                Ok(checks) => checks,
                Err(error) => return RuleResult::fail(self.id(), vec![error.to_string()]),
            };
            let mut reasons = Vec::new();
            if checks.check.is_empty() {
                reasons.push(format!("{CHECKS_FILE} declares no `[[check]]`"));
            }
            reasons.extend(format_problems(checks));
            for check in &checks.check {
                let has_run = input
                    .github
                    .check_runs
                    .iter()
                    .any(|run| run.name == check.name);
                if !has_run {
                    reasons.push(format!(
                        "the declared check `{}` has no check run on the default branch head {}",
                        check.name,
                        input.commit.get(..7).unwrap_or(&input.commit)
                    ));
                }
            }
            RuleResult::fail(self.id(), reasons)
        })
    }
}

/// Unique, non-empty names that are no Loom check; non-empty commands (contract 1.1).
fn format_problems(checks: &ChecksToml) -> Vec<String> {
    let mut reasons = Vec::new();
    let mut seen = BTreeSet::new();
    let scheduled = checks
        .scheduled
        .iter()
        .map(|s| (s.name.as_str(), s.command.as_str()));
    let entries = checks
        .check
        .iter()
        .map(|c| (c.name.as_str(), c.command.as_str()))
        .chain(scheduled);
    for (name, command) in entries {
        if name.trim().is_empty() {
            reasons.push(format!("{CHECKS_FILE}: a check has an empty name"));
        } else if !seen.insert(name) {
            reasons.push(format!("{CHECKS_FILE}: the name `{name}` is used twice"));
        }
        if LOOM_CHECKS.contains(&name) {
            reasons.push(format!(
                "{CHECKS_FILE}: `{name}` is a Loom check and cannot be declared"
            ));
        }
        if command.trim().is_empty() {
            reasons.push(format!(
                "{CHECKS_FILE}: the check `{name}` has an empty command"
            ));
        }
    }
    reasons
}
