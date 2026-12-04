//! R11: every declared check is green on the default branch head.

use crate::audit::{AuditInput, AuditRule};
use crate::ports::BoxFuture;
use crate::report::{RuleId, RuleResult, Verdict};

/// Conclusions that are not red.
const GREEN: [&str; 3] = ["success", "neutral", "skipped"];

/// R11 Main stays green.
pub struct MainGreen;

impl AuditRule for MainGreen {
    fn id(&self) -> RuleId {
        RuleId::R11
    }

    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult> {
        Box::pin(async move {
            // A checks.toml that cannot be read is R2's failure.
            let Ok(checks) = &input.loom.checks else {
                return RuleResult::pass_with(self.id(), "no declared checks to judge");
            };
            let mut failures = Vec::new();
            let mut notes = Vec::new();
            for check in &checks.check {
                // The facts list a check's runs oldest first, so the last is the latest. A
                // check without a run is R2's failure.
                let Some(run) = input
                    .github
                    .check_runs
                    .iter()
                    .rfind(|run| run.name == check.name)
                else {
                    continue;
                };
                if run.status != "completed" {
                    notes.push(format!(
                        "the check `{}` is still {}, so it is not judged ({})",
                        check.name,
                        run.status.replace('_', " "),
                        run.url
                    ));
                    continue;
                }
                let conclusion = run.conclusion.as_deref().unwrap_or("none");
                if !GREEN.contains(&conclusion) {
                    failures.push(format!(
                        "the latest run of the check `{}` concluded {conclusion}: {}",
                        check.name, run.url
                    ));
                }
            }
            let mut result = RuleResult::fail(self.id(), failures);
            if result.verdict == Verdict::Pass {
                result.reasons = notes;
            }
            result
        })
    }
}
