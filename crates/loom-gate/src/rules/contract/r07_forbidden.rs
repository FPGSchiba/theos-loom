//! R7 (contract side): a Loom PR changes no forbidden path of its component.

use crate::contract::{ContractInput, ContractRule};
use crate::report::{RuleId, RuleResult};
use crate::rules::common::forbidden_glob;

/// R7 Forbidden paths.
pub struct Forbidden;

impl ContractRule for Forbidden {
    fn id(&self) -> RuleId {
        RuleId::R7
    }

    fn check(&self, input: &ContractInput) -> RuleResult {
        let Some(run) = &input.run else {
            return RuleResult::not_applicable(
                self.id(),
                "a pull request of Jann's: forbidden paths bind Loom's pull requests only",
            );
        };
        let Some(plan) = &input.plan else {
            return RuleResult::not_applicable(
                self.id(),
                "no planning repo to read `component.toml` from",
            );
        };
        let globs = match &plan.forbidden {
            Ok(globs) => globs,
            Err(reason) => return RuleResult::fail(self.id(), vec![reason.clone()]),
        };
        let mut reasons = Vec::new();
        for glob in globs {
            let matcher = match forbidden_glob(glob) {
                Ok(matcher) => matcher,
                Err(error) => {
                    reasons.push(format!(
                        "component.toml: forbidden_paths `{glob}` is not a glob: {error}"
                    ));
                    continue;
                }
            };
            reasons.extend(
                input
                    .changes
                    .iter()
                    .filter(|change| matcher.is_match(&change.path))
                    .map(|change| {
                        format!(
                            "`{}` matches the forbidden path `{glob}` of component.toml; a Loom run of {} may not change it",
                            change.path, run.story
                        )
                    }),
            );
        }
        RuleResult::fail(self.id(), reasons)
    }
}
