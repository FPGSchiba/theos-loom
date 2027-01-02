//! Which epics and stories a pass is about: those in the planning repo, and those that have a
//! state but are gone from it.

use std::collections::{HashMap, HashSet};

use loom_core::reconcile::Mark;
use loom_core::state::{ItemKind, ItemRef, ItemSnapshot, ItemStatus};

use super::{Cx, GatherInput};
use crate::poll::Planned;

/// One item of the pass.
pub(super) struct Subject<'a> {
    /// The item; an item with a state keeps the identity its first event gave it (P02 R-f).
    pub(super) item: ItemRef,
    /// `Dropped` for an item gone from the planning repo.
    pub(super) mark: Mark,
    /// The item as the poll read it; `None` when it is gone.
    pub(super) planned: Option<&'a Planned>,
}

impl Subject<'_> {
    /// The item's current status.
    pub(super) fn status(&self, cx: &Cx<'_>) -> Option<ItemStatus> {
        cx.states
            .get(&(self.item.kind, self.item.key.clone()))
            .map(|snap| snap.status)
    }
}

/// The items of the poll, then the items with a state that the planning repo no longer has and
/// the poll did not leave out.
pub(super) fn of<'a>(
    input: &'a GatherInput<'a>,
    states: &HashMap<(ItemKind, String), ItemSnapshot>,
) -> Vec<Subject<'a>> {
    let mut subjects: Vec<Subject<'a>> = input
        .poll
        .items
        .iter()
        .map(|planned| Subject {
            item: states
                .get(&(planned.item.kind, planned.item.key.clone()))
                .map_or_else(|| planned.item.clone(), |snap| snap.item.clone()),
            mark: planned.mark,
            planned: Some(planned),
        })
        .collect();
    let present: HashSet<(ItemKind, &str)> = input
        .poll
        .items
        .iter()
        .map(|p| (p.item.kind, p.item.key.as_str()))
        .collect();
    let left_out: HashSet<&str> = input
        .poll
        .skipped
        .iter()
        .filter_map(|s| s.key.as_deref())
        .collect();
    // A file that did not read at all may be the item a state belongs to: with one, no item is
    // said to be gone.
    let unread = input.poll.skipped.iter().any(|s| s.key.is_none());
    let mut gone: Vec<&ItemSnapshot> = states
        .values()
        .filter(|_| !unread)
        .filter(|snap| !present.contains(&(snap.item.kind, snap.item.key.as_str())))
        .filter(|snap| !left_out.contains(snap.item.key.as_str()))
        .collect();
    gone.sort_by_key(|snap| (snap.item.key.clone(), snap.item.kind == ItemKind::Story));
    subjects.extend(gone.into_iter().map(|snap| Subject {
        item: snap.item.clone(),
        mark: Mark::Dropped,
        planned: None,
    }));
    subjects
}
