//! R7 (audit side): every forbidden-path glob compiles and matches a tracked path.

use crate::audit::{AuditInput, AuditRule};
use crate::plan_criteria::forbidden_paths;
use crate::ports::BoxFuture;
use crate::report::{RuleId, RuleResult};
use crate::rules::common::forbidden_glob;

/// R7 Forbidden paths.
pub struct Forbidden;

impl AuditRule for Forbidden {
    fn id(&self) -> RuleId {
        RuleId::R7
    }

    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult> {
        Box::pin(async move {
            let Some(plan) = &input.plan else {
                return RuleResult::not_applicable(
                    self.id(),
                    "no planning repo to read `component.toml` from",
                );
            };
            let (folder, globs) = match forbidden_paths(plan.repo, &plan.component) {
                Ok(found) => found,
                Err(reason) => return RuleResult::fail(self.id(), vec![reason]),
            };
            let mut reasons = Vec::new();
            for glob in globs {
                let matcher = match forbidden_glob(glob) {
                    Ok(matcher) => matcher,
                    Err(error) => {
                        reasons.push(format!(
                            "{folder}/component.toml: forbidden_paths `{glob}` is not a glob: {error}"
                        ));
                        continue;
                    }
                };
                if !input.files.iter().any(|path| matcher.is_match(path)) {
                    reasons.push(format!(
                        "{folder}/component.toml: forbidden_paths `{glob}` matches no path the default branch tracks (a typo?)"
                    ));
                }
            }
            RuleResult::fail(self.id(), reasons)
        })
    }
}
