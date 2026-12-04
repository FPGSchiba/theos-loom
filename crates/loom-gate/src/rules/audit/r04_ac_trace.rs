//! R4: every tag names a known criterion, and every criterion of a merged story has a tag.

use std::collections::BTreeSet;

use crate::audit::{AuditInput, AuditRule};
use crate::plan_criteria::{criteria_of_story, known_criteria};
use crate::ports::BoxFuture;
use crate::report::{CouldNotJudge, Reasons, RuleId, RuleResult};
use crate::rules::common::unknown_tag_reasons;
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
            let mut reasons = Reasons::new();
            let mut tags = Vec::new();
            let mut unreadable = false;
            for path in &input.files {
                match input.checkout.read(&input.commit, path).await {
                    Ok(Some(bytes)) => tags.extend(scan_tags(path, &bytes)),
                    Ok(None) => {}
                    Err(error) => {
                        unreadable = true;
                        reasons.could_not_judge(CouldNotJudge(format!(
                            "could not read `{path}`: {error}"
                        )));
                    }
                }
            }
            let known = known_criteria(plan.repo);
            reasons.extend(unknown_tag_reasons(&tags, &known));
            // A file that could not be read may hold the tag a criterion lacks: no criterion is
            // judged untagged then.
            if unreadable {
                return reasons.into_result(self.id());
            }
            let tagged: BTreeSet<&str> = tags
                .iter()
                .flat_map(|tag| tag.ids.iter().map(String::as_str))
                .collect();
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
            reasons.into_result(self.id())
        })
    }
}
