//! R4: every tag names a known criterion, and every criterion of a merged story has a tag.

use std::collections::BTreeSet;

use crate::audit::{AuditInput, AuditRule};
use crate::plan_criteria::{criteria_of_story, known_criteria};
use crate::ports::BoxFuture;
use crate::report::{RuleId, RuleResult};
use crate::tags::scan_tags;

/// R4 Tests prove ACs.
pub struct AcTrace;

impl AuditRule for AcTrace {
    fn id(&self) -> RuleId {
        RuleId::R4
    }

    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult> {
        Box::pin(async move {
            let Some(plan) = &input.plan else {
                return RuleResult::not_applicable(
                    self.id(),
                    "no planning repo to read the criteria from",
                );
            };
            let mut tags = Vec::new();
            for path in &input.files {
                match input.checkout.read(&input.commit, path).await {
                    Ok(Some(bytes)) => tags.extend(scan_tags(path, &bytes)),
                    Ok(None) => {}
                    Err(error) => {
                        return RuleResult::fail(
                            self.id(),
                            vec![format!("could not read `{path}`: {error}")],
                        );
                    }
                }
            }
            let known = known_criteria(plan.repo);
            let mut reasons = Vec::new();
            let mut tagged = BTreeSet::new();
            for tag in &tags {
                for id in &tag.ids {
                    if known.contains(id) {
                        tagged.insert(id.as_str());
                    } else {
                        reasons.push(format!(
                            "{} line {}: the tag names `{id}`, which is no criterion of the project",
                            tag.path, tag.line
                        ));
                    }
                }
            }
            let component = plan.repo.components.iter().find(|c| c.id == plan.component);
            for story in &plan.merged_stories {
                // A merged story the planning repo no longer has is not this rule's to judge.
                let criteria = component.and_then(|c| criteria_of_story(c, story));
                for criterion in criteria.into_iter().flatten() {
                    if !tagged.contains(criterion.id.as_str()) {
                        reasons.push(format!(
                            "the criterion `{}` of the merged story {story} has no `AC:` tag: {}",
                            criterion.id, criterion.text
                        ));
                    }
                }
            }
            RuleResult::fail(self.id(), reasons)
        })
    }
}
