//! The error of a move the state machines don't allow.

use super::item::ItemKind;

/// A move the state machine of an item's kind doesn't allow.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{kind} can't move from {} to {to}", from.unwrap_or("not seen"))]
pub struct IllegalTransition {
    /// What kind of item was moved.
    pub kind: ItemKind,
    /// The plain state name the item is in, or `None` when it was not seen yet.
    pub from: Option<&'static str>,
    /// The plain state name asked for.
    pub to: &'static str,
}

#[cfg(test)]
mod tests {
    use super::{IllegalTransition, ItemKind};

    // AC: TU-02.1
    #[test]
    fn illegal_message() {
        let story = IllegalTransition {
            kind: ItemKind::Story,
            from: Some("refined"),
            to: "merged",
        };
        assert_eq!(story.to_string(), "story can't move from refined to merged");
        let epic = IllegalTransition {
            kind: ItemKind::Epic,
            from: None,
            to: "done",
        };
        assert_eq!(epic.to_string(), "epic can't move from not seen to done");
    }
}
