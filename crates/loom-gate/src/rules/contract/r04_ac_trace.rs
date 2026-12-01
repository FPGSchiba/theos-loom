//! R4 (contract side): the story's criteria are tagged, and the changed files tag known ids.

use crate::contract::{ContractInput, ContractRule};
use crate::report::{RuleId, RuleResult};
use crate::rules::common::unknown_tag_reasons;

/// R4 Tests prove ACs.
pub struct AcTrace;

impl ContractRule for AcTrace {
    fn id(&self) -> RuleId {
        RuleId::R4
    }

    fn check(&self, input: &ContractInput) -> RuleResult {
        let Some(plan) = &input.plan else {
            return RuleResult::not_applicable(
                self.id(),
                "no planning repo to read the criteria from",
            );
        };
        let mut reasons = unknown_tag_reasons(&input.changed_file_tags, &plan.project_criteria);
        let Some(run) = &input.run else {
            // A PR of Jann's has no story; an unknown id in a changed file still fails.
            if reasons.is_empty() {
                return RuleResult::not_applicable(self.id(), "no story: a pull request of Jann's");
            }
            return RuleResult::fail(self.id(), reasons);
        };
        match &plan.story_criteria {
            None => reasons.push(format!(
                "the run {} names the story {}, which the planning repo does not have",
                run.run_id, run.story
            )),
            Some(criteria) => reasons.extend(
                criteria
                    .iter()
                    .filter(|c| !input.head_tag_ids.contains(&c.id))
                    .map(|c| {
                        format!(
                            "the criterion `{}` of the story {} has no `AC:` tag at the head: {}",
                            c.id, run.story, c.text
                        )
                    }),
            ),
        }
        RuleResult::fail(self.id(), reasons)
    }
}
