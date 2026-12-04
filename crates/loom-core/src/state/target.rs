//! The state a move asks for.

use super::epic::EpicStatus;
use super::illegal::IllegalTransition;
use super::item::{ItemKind, ItemStatus};
use super::story::StoryStatus;
use super::{EpicState, StoryState};

/// The state a move asks for, by kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// An epic's target state.
    Epic(EpicState),
    /// A story's target state.
    Story(StoryState),
}

impl Target {
    /// The kind of item this target is for.
    #[must_use]
    pub fn kind(self) -> ItemKind {
        match self {
            Self::Epic(_) => ItemKind::Epic,
            Self::Story(_) => ItemKind::Story,
        }
    }

    /// The plain state name.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Epic(s) => s.name(),
            Self::Story(s) => s.name(),
        }
    }

    /// The status after the move, from the current one (`None`: not seen yet).
    ///
    /// # Errors
    /// [`IllegalTransition`] when the item's state machine doesn't allow the move.
    pub fn next(self, current: Option<ItemStatus>) -> Result<ItemStatus, IllegalTransition> {
        Ok(match self {
            Self::Epic(to) => {
                let from = match current {
                    Some(ItemStatus::Epic(s)) => Some(s),
                    _ => None,
                };
                ItemStatus::Epic(EpicStatus::next(from, to)?)
            }
            Self::Story(to) => {
                let from = match current {
                    Some(ItemStatus::Story(s)) => Some(s),
                    _ => None,
                };
                ItemStatus::Story(StoryStatus::next(from, to)?)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::Target;
    use crate::state::{EpicState, ItemKind, ItemStatus, StoryState, StoryStatus};

    #[test]
    fn a_target_names_its_kind_and_state() {
        assert_eq!(Target::Epic(EpicState::Active).kind(), ItemKind::Epic);
        assert_eq!(Target::Story(StoryState::InReview).name(), "in-review");
        assert_eq!(
            Target::Story(StoryState::Queued).next(None),
            Ok(ItemStatus::Story(StoryStatus::Queued))
        );
        assert!(Target::Story(StoryState::Merged).next(None).is_err());
    }
}
