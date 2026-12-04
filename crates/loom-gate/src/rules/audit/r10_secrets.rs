//! R10: a check scans for secrets, and gitleaks finds none in the default branch's tree.

use crate::audit::{AuditInput, AuditRule};
use crate::config::CheckRole;
use crate::ports::BoxFuture;
use crate::report::{CouldNotJudge, Reasons, RuleId, RuleResult};

/// R10 Secrets.
pub struct Secrets;

impl AuditRule for Secrets {
    fn id(&self) -> RuleId {
        RuleId::R10
    }

    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult> {
        Box::pin(async move {
            let mut reasons = Reasons::new();
            match &input.loom.checks {
                Ok(checks) => {
                    let has_role = checks
                        .check
                        .iter()
                        .any(|c| c.roles.contains(&CheckRole::Secrets));
                    if !has_role {
                        reasons.push(
                            ".loom/checks.toml: no declared check has `roles = [\"secrets\"]`"
                                .to_owned(),
                        );
                    }
                }
                Err(error) => reasons.push(format!(
                    "no declared check with the role `secrets` can be found: {error}"
                )),
            }
            let short = input.commit.get(..7).unwrap_or(&input.commit);
            match input.secret_scan.scan(input.checkout, &input.commit).await {
                // A finding is reported by rule, file, line and commit, never with the secret.
                Ok(findings) => reasons.extend(findings.iter().map(|f| {
                    format!(
                        "gitleaks rule `{}` found a secret in `{}` line {} (commit {short})",
                        f.rule, f.file, f.line
                    )
                })),
                Err(error) => reasons.could_not_judge(CouldNotJudge(format!(
                    "gitleaks (`{}`) could not scan commit {short}: {error}",
                    input.secret_scan.gitleaks.display()
                ))),
            }
            reasons.into_result(self.id())
        })
    }
}
