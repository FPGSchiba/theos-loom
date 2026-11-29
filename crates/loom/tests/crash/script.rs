//! The scripted run of the crash test (spec P02 §5.7).
//!
//! One component (`web`), one epic (`SH-1`) and two stories (`SH-2`, `SH-3`) of the fixture
//! planning repo. Every move is legal by the state machines of `loom_core::state`.

use loom_core::state::{Actor, Cause, EpicState, ItemKind, ItemRef, StoryState};
use loom_store::state::{MoveRequest, Target};

/// The project of the fixture.
pub const PROJECT: &str = "shop";
/// The component of the fixture.
const COMPONENT: &str = "web";
/// The epic of the fixture.
const EPIC: &str = "SH-1";
/// The file Jann commits between two flushes, outside `_state/`.
pub const JANN_FILE: &str = "notes.md";
/// Its text: a CRLF line too, so that a line-ending conversion would show.
pub const JANN_TEXT: &str = "Jann's note.\r\nWritten between two flushes.\n";

/// One step of the script.
#[derive(Debug, Clone)]
pub enum Step {
    /// Apply a move.
    Move(MoveRequest),
    /// Flush the state to the planning repo.
    Flush,
    /// Jann commits [`JANN_FILE`] and pushes.
    JannCommit,
}

/// A step as written in the table below: a move of an item, a flush or Jann's commit.
enum Line {
    Move(&'static str, Target, Actor),
    Flush,
    JannCommit,
}

fn epic(to: EpicState, actor: Actor) -> Line {
    Line::Move(EPIC, Target::Epic(to), actor)
}

fn story(key: &'static str, to: StoryState, actor: Actor) -> Line {
    Line::Move(key, Target::Story(to), actor)
}

/// The script, in order: 21 moves, a flush after every three or four, Jann's commit between two
/// flushes. Two stories, not the spec's three, so that the test stays under two minutes (spec §8
/// risk 2: shorten the script, never the crash points).
fn lines() -> Vec<Line> {
    use Actor::{Decider, Jann, Loom};
    use EpicState as E;
    use StoryState as S;
    vec![
        epic(E::Intake, Loom),
        epic(E::Active, Decider),
        story("SH-2", S::Queued, Loom),
        story("SH-3", S::Queued, Decider),
        Line::Flush,
        story("SH-2", S::Refining, Loom),
        story("SH-2", S::Blocked, Loom),
        story("SH-3", S::Refining, Loom),
        Line::Flush,
        // SH-2 unblocked, SH-3 restarted.
        story("SH-2", S::Refining, Jann),
        story("SH-3", S::Queued, Jann),
        story("SH-2", S::Refined, Decider),
        Line::Flush,
        Line::JannCommit,
        // Jann changed the epic.
        epic(E::Intake, Jann),
        epic(E::Active, Decider),
        story("SH-3", S::Refining, Loom),
        Line::Flush,
        story("SH-2", S::Implementing, Loom),
        story("SH-3", S::Refined, Decider),
        story("SH-2", S::InReview, Loom),
        Line::Flush,
        story("SH-3", S::Implementing, Loom),
        story("SH-2", S::Merged, Jann),
        story("SH-3", S::InReview, Loom),
        Line::Flush,
        story("SH-3", S::Merged, Jann),
        epic(E::Done, Loom),
        Line::Flush,
    ]
}

fn item(key: &str) -> ItemRef {
    let is_epic = key == EPIC;
    ItemRef {
        project: PROJECT.into(),
        kind: if is_epic {
            ItemKind::Epic
        } else {
            ItemKind::Story
        },
        key: key.into(),
        component: COMPONENT.into(),
        epic: (!is_epic).then(|| EPIC.to_owned()),
    }
}

/// The steps of the script; a move at step `n` (from 1) has the idempotency key `script:<n>`.
pub fn steps() -> Vec<Step> {
    lines()
        .into_iter()
        .enumerate()
        .map(|(i, line)| match line {
            Line::Move(key, to, actor) => {
                let n = i + 1;
                Step::Move(MoveRequest {
                    item: item(key),
                    to,
                    actor,
                    cause: Cause::Scripted {
                        note: format!("step {n}"),
                    },
                    idempotency_key: format!("script:{n}"),
                })
            }
            Line::Flush => Step::Flush,
            Line::JannCommit => Step::JannCommit,
        })
        .collect()
}
