//! The story state machine.

use serde::{Deserialize, Serialize};

use super::StoryState;
use super::illegal::IllegalTransition;
use super::item::ItemKind;

/// The states a story can be blocked out of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoryWork {
    /// Was queued.
    Queued,
    /// Was being refined.
    Refining,
    /// Was refined.
    Refined,
    /// Was being implemented.
    Implementing,
    /// Was in review.
    InReview,
}

impl StoryWork {
    /// The plain state.
    #[must_use]
    pub fn state(self) -> StoryState {
        match self {
            Self::Queued => StoryState::Queued,
            Self::Refining => StoryState::Refining,
            Self::Refined => StoryState::Refined,
            Self::Implementing => StoryState::Implementing,
            Self::InReview => StoryState::InReview,
        }
    }
}

/// A story's status: its state, and for a blocked story the state it left.
///
/// A blocked story can't come from `merged`; the type can't say it:
///
/// ```compile_fail
/// use loom_core::state::{StoryStatus, StoryWork};
/// let _ = StoryStatus::Blocked { from: StoryWork::Merged };
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StoryStatus {
    /// Waiting for its turn.
    Queued,
    /// Being refined.
    Refining,
    /// Spec approved.
    Refined,
    /// Being implemented.
    Implementing,
    /// Under review.
    InReview,
    /// Waiting on something outside the story.
    Blocked {
        /// The state it was blocked out of.
        from: StoryWork,
    },
    /// Merged.
    Merged,
}

impl From<StoryWork> for StoryStatus {
    fn from(work: StoryWork) -> Self {
        match work {
            StoryWork::Queued => Self::Queued,
            StoryWork::Refining => Self::Refining,
            StoryWork::Refined => Self::Refined,
            StoryWork::Implementing => Self::Implementing,
            StoryWork::InReview => Self::InReview,
        }
    }
}

impl StoryStatus {
    /// The status after moving to `to`, from `current` (`None`: not seen yet); the rows of
    /// spec P02 §5.2. A move to the state the story is in is illegal.
    ///
    /// # Errors
    /// [`IllegalTransition`] when the table doesn't allow the move.
    pub fn next(current: Option<Self>, to: StoryState) -> Result<Self, IllegalTransition> {
        use StoryState as T;
        let status = match (current, to) {
            (Some(Self::Queued), T::Refining) => Self::Refining,
            (Some(Self::Refining), T::Refined) => Self::Refined,
            (Some(Self::Refined), T::Implementing) => Self::Implementing,
            (Some(Self::Implementing), T::InReview) => Self::InReview,
            (Some(Self::InReview), T::Merged) => Self::Merged,
            (
                None
                | Some(
                    Self::Refining
                    | Self::Refined
                    | Self::Implementing
                    | Self::InReview
                    | Self::Blocked { .. },
                ),
                T::Queued,
            ) => Self::Queued,
            (Some(Self::Queued), T::Blocked) => Self::Blocked {
                from: StoryWork::Queued,
            },
            (Some(Self::Refining), T::Blocked) => Self::Blocked {
                from: StoryWork::Refining,
            },
            (Some(Self::Refined), T::Blocked) => Self::Blocked {
                from: StoryWork::Refined,
            },
            (Some(Self::Implementing), T::Blocked) => Self::Blocked {
                from: StoryWork::Implementing,
            },
            (Some(Self::InReview), T::Blocked) => Self::Blocked {
                from: StoryWork::InReview,
            },
            (Some(Self::Blocked { from }), t) if t == from.state() => from.into(),
            _ => {
                return Err(IllegalTransition {
                    kind: ItemKind::Story,
                    from: current.map(|s| s.state().name()),
                    to: to.name(),
                });
            }
        };
        Ok(status)
    }

    /// The plain state.
    #[must_use]
    pub fn state(self) -> StoryState {
        match self {
            Self::Queued => StoryState::Queued,
            Self::Refining => StoryState::Refining,
            Self::Refined => StoryState::Refined,
            Self::Implementing => StoryState::Implementing,
            Self::InReview => StoryState::InReview,
            Self::Blocked { .. } => StoryState::Blocked,
            Self::Merged => StoryState::Merged,
        }
    }

    /// The state a blocked story left, `None` when not blocked.
    #[must_use]
    pub fn blocked_from(self) -> Option<StoryState> {
        match self {
            Self::Blocked { from } => Some(from.state()),
            _ => None,
        }
    }

    /// Rebuilds a status from its stored parts; `None` for a combination the type can't hold.
    #[must_use]
    pub fn from_parts(state: StoryState, blocked_from: Option<StoryState>) -> Option<Self> {
        let work = |s| match s {
            StoryState::Queued => Some(StoryWork::Queued),
            StoryState::Refining => Some(StoryWork::Refining),
            StoryState::Refined => Some(StoryWork::Refined),
            StoryState::Implementing => Some(StoryWork::Implementing),
            StoryState::InReview => Some(StoryWork::InReview),
            StoryState::Blocked | StoryState::Merged => None,
        };
        match (state, blocked_from) {
            (StoryState::Blocked, Some(from)) => work(from).map(|from| Self::Blocked { from }),
            (StoryState::Blocked, None) | (_, Some(_)) => None,
            (StoryState::Merged, None) => Some(Self::Merged),
            (plain, None) => work(plain).map(Self::from),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{StoryState, StoryStatus};
    use super::{StoryState as T, StoryStatus as S, StoryWork as W};

    const TARGETS: [StoryState; 7] = [
        T::Queued,
        T::Refining,
        T::Refined,
        T::Implementing,
        T::InReview,
        T::Blocked,
        T::Merged,
    ];

    const WORK: [W; 5] = [
        W::Queued,
        W::Refining,
        W::Refined,
        W::Implementing,
        W::InReview,
    ];

    /// The allowed targets of one `from`, written out literally from spec §5.2.
    fn expected(from: Option<StoryStatus>) -> Vec<(StoryState, StoryStatus)> {
        let blocked = |w| (T::Blocked, S::Blocked { from: w });
        match from {
            Some(S::Queued) => vec![(T::Refining, S::Refining), blocked(W::Queued)],
            Some(S::Refining) => vec![
                (T::Refined, S::Refined),
                (T::Queued, S::Queued),
                blocked(W::Refining),
            ],
            Some(S::Refined) => vec![
                (T::Implementing, S::Implementing),
                (T::Queued, S::Queued),
                blocked(W::Refined),
            ],
            Some(S::Implementing) => vec![
                (T::InReview, S::InReview),
                (T::Queued, S::Queued),
                blocked(W::Implementing),
            ],
            Some(S::InReview) => vec![
                (T::Merged, S::Merged),
                (T::Queued, S::Queued),
                blocked(W::InReview),
            ],
            // Blocked out of `queued`: `queued` is both the state it left and the restart target.
            None | Some(S::Blocked { from: W::Queued }) => vec![(T::Queued, S::Queued)],
            Some(S::Blocked { from: W::Refining }) => {
                vec![(T::Refining, S::Refining), (T::Queued, S::Queued)]
            }
            Some(S::Blocked { from: W::Refined }) => {
                vec![(T::Refined, S::Refined), (T::Queued, S::Queued)]
            }
            Some(S::Blocked {
                from: W::Implementing,
            }) => vec![(T::Implementing, S::Implementing), (T::Queued, S::Queued)],
            Some(S::Blocked { from: W::InReview }) => {
                vec![(T::InReview, S::InReview), (T::Queued, S::Queued)]
            }
            Some(S::Merged) => vec![],
        }
    }

    // AC: TU-02.1
    #[test]
    fn story_every_pair() {
        let mut froms = vec![
            None,
            Some(S::Queued),
            Some(S::Refining),
            Some(S::Refined),
            Some(S::Implementing),
            Some(S::InReview),
            Some(S::Merged),
        ];
        froms.extend(WORK.map(|from| Some(S::Blocked { from })));
        let mut cases = 0;
        for from in froms {
            let allowed = expected(from);
            for to in TARGETS {
                cases += 1;
                let got = S::next(from, to);
                if let Some((_, status)) = allowed.iter().find(|(t, _)| *t == to) {
                    assert_eq!(got, Ok(*status), "{from:?} -> {to:?}");
                } else {
                    let err = got.expect_err("must be illegal");
                    assert_eq!(
                        err.from,
                        from.map(|s| s.state().name()),
                        "{from:?} -> {to:?}"
                    );
                    assert_eq!(err.to, to.name());
                }
            }
        }
        assert_eq!(cases, (1 + 6 + 5) * 7);
    }

    // AC: TU-02.1
    #[test]
    fn from_parts_rejects_impossible() {
        assert_eq!(S::from_parts(T::Blocked, None), None);
        assert_eq!(S::from_parts(T::Blocked, Some(T::Blocked)), None);
        assert_eq!(S::from_parts(T::Blocked, Some(T::Merged)), None);
        assert_eq!(S::from_parts(T::Queued, Some(T::Queued)), None);
        let mut all = vec![
            S::Queued,
            S::Refining,
            S::Refined,
            S::Implementing,
            S::InReview,
            S::Merged,
        ];
        all.extend(WORK.map(|from| S::Blocked { from }));
        for status in all {
            assert_eq!(
                S::from_parts(status.state(), status.blocked_from()),
                Some(status)
            );
        }
    }
}
