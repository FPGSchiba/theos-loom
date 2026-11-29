//! What an item is, and the status it is in.

use serde::{Deserialize, Serialize};

use super::epic::EpicStatus;
use super::story::StoryStatus;
use super::{EpicState, StoryState};

/// The kind of an item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ItemKind {
    /// An epic.
    Epic,
    /// A story.
    Story,
}

impl std::fmt::Display for ItemKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Epic => "epic",
            Self::Story => "story",
        })
    }
}

/// Names one epic or story.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ItemRef {
    /// The project.
    pub project: String,
    /// Epic or story.
    pub kind: ItemKind,
    /// The item's key.
    pub key: String,
    /// The component it belongs to.
    pub component: String,
    /// The key of its epic; stories only.
    pub epic: Option<String>,
}

/// The status of an item of either kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemStatus {
    /// An epic's status.
    Epic(EpicStatus),
    /// A story's status.
    Story(StoryStatus),
}

impl ItemStatus {
    /// The kind of item this status belongs to.
    #[must_use]
    pub fn kind(self) -> ItemKind {
        match self {
            Self::Epic(_) => ItemKind::Epic,
            Self::Story(_) => ItemKind::Story,
        }
    }

    /// The plain state name (`blocked` for a blocked item).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Epic(s) => s.state().name(),
            Self::Story(s) => s.state().name(),
        }
    }

    /// The plain name of the state a blocked item left, `None` when not blocked.
    #[must_use]
    pub fn blocked_from_name(self) -> Option<&'static str> {
        match self {
            Self::Epic(s) => s.blocked_from().map(EpicState::name),
            Self::Story(s) => s.blocked_from().map(StoryState::name),
        }
    }
}

/// An item and its current status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemSnapshot {
    /// The item.
    pub item: ItemRef,
    /// Its status.
    pub status: ItemStatus,
}

#[cfg(test)]
mod tests {
    use super::ItemStatus;
    use crate::state::{EpicStatus, EpicWork, StoryStatus, StoryWork};

    // AC: TU-02.1
    #[test]
    fn plain_names_for_the_database() {
        let blocked = ItemStatus::Story(StoryStatus::Blocked {
            from: StoryWork::InReview,
        });
        assert_eq!(blocked.name(), "blocked");
        assert_eq!(blocked.blocked_from_name(), Some("in-review"));
        let done = ItemStatus::Epic(EpicStatus::Done);
        assert_eq!(done.name(), "done");
        assert_eq!(done.blocked_from_name(), None);
        let epic = ItemStatus::Epic(EpicStatus::Blocked {
            from: EpicWork::Slicing,
        });
        assert_eq!(epic.kind().to_string(), "epic");
        assert_eq!(epic.blocked_from_name(), Some("slicing"));
    }
}
