//! `waits_for`: the dependencies of a story that are not done yet (R-d).

use loom_core::state::{EpicStatus, ItemKind, ItemStatus, StoryStatus};

use super::Cx;
use super::subjects::Subject;

/// The keys a story waits for: its `after` and `needs` (and its epic's prerequisites) as
/// `DependencyGraph::waits_for` has them, less those that are done: a story is done when
/// `merged`, an epic when `done`. A key without a state, or a dropped item, still holds the story
/// back (R-r). Epics wait for nothing here.
pub(super) fn waits_for(cx: &Cx<'_>, subject: &Subject<'_>) -> Vec<String> {
    let Some(planned) = subject
        .planned
        .filter(|_| subject.item.kind == ItemKind::Story)
    else {
        return Vec::new();
    };
    planned
        .waits_for
        .iter()
        .filter(|key| !is_done(cx, key))
        .cloned()
        .collect()
}

fn is_done(cx: &Cx<'_>, key: &str) -> bool {
    let status = |kind| cx.states.get(&(kind, key.to_owned())).map(|s| s.status);
    matches!(
        status(ItemKind::Story),
        Some(ItemStatus::Story(StoryStatus::Merged))
    ) || matches!(
        status(ItemKind::Epic),
        Some(ItemStatus::Epic(EpicStatus::Done))
    )
}
