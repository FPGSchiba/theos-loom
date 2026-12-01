//! R7 (audit side): every forbidden-path glob compiles and matches a tracked path.

use globset::GlobBuilder;

use crate::audit::{AuditInput, AuditRule};
use crate::ports::BoxFuture;
use crate::report::{RuleId, RuleResult};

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
            let Some(component) = plan.repo.components.iter().find(|c| c.id == plan.component)
            else {
                return RuleResult::fail(
                    self.id(),
                    vec![format!(
                        "the component `{}` is not in the planning repo",
                        plan.component
                    )],
                );
            };
            let Some(settings) = &component.settings else {
                return RuleResult::fail(
                    self.id(),
                    vec![format!(
                        "{}/component.toml is missing or does not parse",
                        component.path
                    )],
                );
            };
            let mut reasons = Vec::new();
            for glob in &settings.component.forbidden_paths {
                let matcher = match GlobBuilder::new(glob).literal_separator(true).build() {
                    Ok(glob) => glob.compile_matcher(),
                    Err(error) => {
                        reasons.push(format!(
                            "{}/component.toml: forbidden_paths `{glob}` is not a glob: {}",
                            component.path,
                            error.kind()
                        ));
                        continue;
                    }
                };
                if !input.files.iter().any(|path| matcher.is_match(path)) {
                    reasons.push(format!(
                        "{}/component.toml: forbidden_paths `{glob}` matches no path the default branch tracks (a typo?)",
                        component.path
                    ));
                }
            }
            RuleResult::fail(self.id(), reasons)
        })
    }
}
