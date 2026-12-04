//! R3: branch protection requires every check, squash only, linear history, no bypass.

use crate::audit::{AuditInput, AuditRule};
use crate::ports::{BoxFuture, RequiredCheck};
use crate::report::{RuleId, RuleResult};

/// The checks Loom's GitHub App posts; each is required with the App as its source.
const LOOM_CHECKS: [&str; 3] = ["loom-contract", "loom-review", "loom-approval"];

/// R3 Required checks.
pub struct RequiredChecks;

impl AuditRule for RequiredChecks {
    fn id(&self) -> RuleId {
        RuleId::R3
    }

    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult> {
        Box::pin(async move {
            let protection = &input.github.protection;
            if !protection.exists {
                return RuleResult::fail(
                    self.id(),
                    vec!["the default branch has no protection (no ruleset, no classic branch protection)".to_owned()],
                );
            }
            let mut reasons = Vec::new();
            // A checks.toml that cannot be read is R2's failure; there are no declared checks to look for.
            if let Ok(checks) = &input.loom.checks {
                for check in &checks.check {
                    if !has_context(&protection.required_checks, &check.name) {
                        reasons.push(format!(
                            "the declared check `{}` is not a required status check",
                            check.name
                        ));
                    }
                }
            }
            for name in LOOM_CHECKS {
                loom_check(
                    &protection.required_checks,
                    name,
                    input.app_id,
                    &mut reasons,
                );
            }
            let settings = &input.github.settings;
            let flags = [
                (
                    protection.strict,
                    "strict status checks are off: branches must be up to date before merging",
                ),
                (
                    protection.pull_request_required,
                    "pull requests are not required: pushes can reach the branch directly",
                ),
                (protection.force_push_blocked, "force pushes are allowed"),
                (
                    protection.deletion_blocked,
                    "deletion of the branch is allowed",
                ),
                (protection.linear_history, "linear history is not required"),
                (
                    settings.allow_squash_merge,
                    "the repository does not allow squash merges",
                ),
                (
                    !settings.allow_merge_commit,
                    "the repository allows merge commits",
                ),
                (
                    !settings.allow_rebase_merge,
                    "the repository allows rebase merges",
                ),
            ];
            reasons.extend(
                flags
                    .into_iter()
                    .filter(|(ok, _)| !ok)
                    .map(|(_, reason)| reason.to_owned()),
            );
            if protection.bypass_unknown.is_empty() {
                if protection.bypass_possible {
                    reasons.push("administrators or other actors can bypass the protection (a ruleset has bypass actors, or classic `enforce_admins` is off)".to_owned());
                }
            } else {
                // Failing closed: an actor the App can't see may bypass the protection.
                reasons.extend(protection.bypass_unknown.iter().map(|name| {
                    format!(
                        "the App cannot see the bypass actors of ruleset `{name}`, so it can't tell that nobody can bypass it (GitHub shows them only to callers that may edit the ruleset)"
                    )
                }));
            }
            if let Some(methods) = &protection.allowed_merge_methods {
                let others: Vec<&str> = methods
                    .iter()
                    .map(String::as_str)
                    .filter(|m| *m != "squash")
                    .collect();
                if !others.is_empty() || !methods.iter().any(|m| m == "squash") {
                    reasons.push(format!(
                        "a ruleset restricts merge methods to {methods:?}; only squash is allowed"
                    ));
                }
            }
            RuleResult::fail(self.id(), reasons)
        })
    }
}

fn has_context(required: &[RequiredCheck], name: &str) -> bool {
    required.iter().any(|c| c.context == name)
}

/// A Loom check must be required, and pinned to the Loom App.
fn loom_check(required: &[RequiredCheck], name: &str, app_id: u64, reasons: &mut Vec<String>) {
    let sources: Vec<&RequiredCheck> = required.iter().filter(|c| c.context == name).collect();
    if sources.is_empty() {
        reasons.push(format!(
            "the Loom check `{name}` is not a required status check"
        ));
    } else if !sources.iter().any(|c| c.app_id == Some(app_id)) {
        let source = sources
            .first()
            .and_then(|c| c.app_id)
            .map_or_else(|| "any source".to_owned(), |id| format!("app {id}"));
        reasons.push(format!(
            "the Loom check `{name}` is required with {source}, expected the Loom App (app {app_id}) as its source"
        ));
    }
}
