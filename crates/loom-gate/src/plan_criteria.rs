//! The acceptance criteria of a planning repo: what R4 (and R7) look up in it.

use std::collections::BTreeSet;

use loom_plan::{Component, Initiative, PlanningRepo, Story};

/// A numbered criterion of a story: its id and its text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StoryCriterion {
    /// The id, such as `ED-12.3`.
    pub id: String,
    /// The criterion's text, for a reason to quote.
    pub text: String,
}

/// Every story of `component`: its initiatives (and their children), epics and backlog.
pub(crate) fn component_stories(component: &Component) -> Vec<&Story> {
    fn initiative<'a>(i: &'a Initiative, out: &mut Vec<&'a Story>) {
        out.extend(&i.stories);
        for epic in &i.epics {
            out.extend(&epic.stories);
        }
        for child in &i.children {
            initiative(child, out);
        }
    }
    let mut out: Vec<&Story> = component.backlog.iter().collect();
    if let Some(i) = &component.initiative {
        initiative(i, &mut out);
    }
    out
}

/// The numbered criteria of the story `key` of `component`; `None` when it has no such story.
pub(crate) fn criteria_of_story(component: &Component, key: &str) -> Option<Vec<StoryCriterion>> {
    let story = component_stories(component)
        .into_iter()
        .find(|s| s.key().is_some_and(|k| k.to_string() == key))?;
    let ids = story.criterion_ids();
    Some(
        ids.iter()
            .zip(story.criteria())
            .map(|(id, criterion)| StoryCriterion {
                id: id.to_string(),
                text: criterion.text.lines().next().unwrap_or_default().to_owned(),
            })
            .collect(),
    )
}

/// The id of every criterion of every story and epic in the planning repo.
pub(crate) fn known_criteria(repo: &PlanningRepo) -> BTreeSet<String> {
    fn initiative(i: &Initiative, out: &mut BTreeSet<String>) {
        for epic in &i.epics {
            if let (Some(key), Some(body)) = (epic.key(), &epic.body) {
                out.extend(
                    body.requirements
                        .iter()
                        .map(|line| format!("{key}.R{}", line.number)),
                );
            }
        }
        for child in &i.children {
            initiative(child, out);
        }
    }
    let mut out = BTreeSet::new();
    for component in &repo.components {
        for story in component_stories(component) {
            out.extend(story.criterion_ids().iter().map(ToString::to_string));
        }
        if let Some(i) = &component.initiative {
            initiative(i, &mut out);
        }
    }
    out
}
