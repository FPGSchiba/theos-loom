//! The epic state machine.

use serde::{Deserialize, Serialize};

use super::EpicState;
use super::illegal::IllegalTransition;
use super::item::ItemKind;

/// The states an epic can be blocked out of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EpicWork {
    /// Was in intake.
    Intake,
    /// Was being sliced.
    Slicing,
    /// Was active.
    Active,
}

impl EpicWork {
    /// The plain state.
    #[must_use]
    pub fn state(self) -> EpicState {
        match self {
            Self::Intake => EpicState::Intake,
            Self::Slicing => EpicState::Slicing,
            Self::Active => EpicState::Active,
        }
    }
}

/// An epic's status: its state, and for a blocked epic the state it left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EpicStatus {
    /// Accepted, not yet sliced.
    Intake,
    /// Being sliced.
    Slicing,
    /// Its stories are being worked.
    Active,
    /// Waiting on something outside the epic.
    Blocked {
        /// The state it was blocked out of.
        from: EpicWork,
    },
    /// All stories merged.
    Done,
}

impl From<EpicWork> for EpicStatus {
    fn from(work: EpicWork) -> Self {
        match work {
            EpicWork::Intake => Self::Intake,
            EpicWork::Slicing => Self::Slicing,
            EpicWork::Active => Self::Active,
        }
    }
}

impl EpicStatus {
    /// The status after moving to `to`, from `current` (`None`: not seen yet); the rows of
    /// spec P02 §5.2. A move to the state the epic is in is illegal.
    ///
    /// # Errors
    /// [`IllegalTransition`] when the table doesn't allow the move.
    pub fn next(current: Option<Self>, to: EpicState) -> Result<Self, IllegalTransition> {
        use EpicState as T;
        let status = match (current, to) {
            (Some(Self::Intake), T::Slicing) => Self::Slicing,
            (Some(Self::Intake | Self::Slicing), T::Active) => Self::Active,
            (Some(Self::Intake), T::Blocked) => Self::Blocked {
                from: EpicWork::Intake,
            },
            (Some(Self::Slicing), T::Blocked) => Self::Blocked {
                from: EpicWork::Slicing,
            },
            (Some(Self::Active), T::Done) => Self::Done,
            (None | Some(Self::Active | Self::Done | Self::Blocked { .. }), T::Intake) => {
                Self::Intake
            }
            (Some(Self::Active), T::Blocked) => Self::Blocked {
                from: EpicWork::Active,
            },
            (Some(Self::Blocked { from }), t) if t == from.state() => from.into(),
            _ => {
                return Err(IllegalTransition {
                    kind: ItemKind::Epic,
                    from: current.map(|s| s.state().name()),
                    to: to.name(),
                });
            }
        };
        Ok(status)
    }

    /// The plain state.
    #[must_use]
    pub fn state(self) -> EpicState {
        match self {
            Self::Intake => EpicState::Intake,
            Self::Slicing => EpicState::Slicing,
            Self::Active => EpicState::Active,
            Self::Blocked { .. } => EpicState::Blocked,
            Self::Done => EpicState::Done,
        }
    }

    /// The state a blocked epic left, `None` when not blocked.
    #[must_use]
    pub fn blocked_from(self) -> Option<EpicState> {
        match self {
            Self::Blocked { from } => Some(from.state()),
            _ => None,
        }
    }

    /// Rebuilds a status from its stored parts; `None` for a combination the type can't hold.
    #[must_use]
    pub fn from_parts(state: EpicState, blocked_from: Option<EpicState>) -> Option<Self> {
        match (state, blocked_from) {
            (EpicState::Intake, None) => Some(Self::Intake),
            (EpicState::Slicing, None) => Some(Self::Slicing),
            (EpicState::Active, None) => Some(Self::Active),
            (EpicState::Done, None) => Some(Self::Done),
            (EpicState::Blocked, Some(EpicState::Intake)) => Some(Self::Blocked {
                from: EpicWork::Intake,
            }),
            (EpicState::Blocked, Some(EpicState::Slicing)) => Some(Self::Blocked {
                from: EpicWork::Slicing,
            }),
            (EpicState::Blocked, Some(EpicState::Active)) => Some(Self::Blocked {
                from: EpicWork::Active,
            }),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{EpicState, EpicStatus};
    use super::{EpicState as T, EpicStatus as S, EpicWork as W};

    const TARGETS: [EpicState; 5] = [T::Intake, T::Slicing, T::Active, T::Blocked, T::Done];

    const ALL: [EpicStatus; 6] = [
        S::Intake,
        S::Slicing,
        S::Active,
        S::Done,
        S::Blocked { from: W::Intake },
        S::Blocked { from: W::Slicing },
    ];

    /// The allowed targets of one `from`, written out literally from spec §5.2.
    fn expected(from: Option<EpicStatus>) -> Vec<(EpicState, EpicStatus)> {
        match from {
            Some(S::Intake) => vec![
                (T::Slicing, S::Slicing),
                (T::Active, S::Active),
                (T::Blocked, S::Blocked { from: W::Intake }),
            ],
            Some(S::Slicing) => vec![
                (T::Active, S::Active),
                (T::Blocked, S::Blocked { from: W::Slicing }),
            ],
            Some(S::Active) => vec![
                (T::Done, S::Done),
                (T::Intake, S::Intake),
                (T::Blocked, S::Blocked { from: W::Active }),
            ],
            // From "not seen", from done, and from blocked-out-of-intake (restart target = state left).
            None | Some(S::Blocked { from: W::Intake } | S::Done) => vec![(T::Intake, S::Intake)],
            Some(S::Blocked { from: W::Slicing }) => {
                vec![(T::Slicing, S::Slicing), (T::Intake, S::Intake)]
            }
            Some(S::Blocked { from: W::Active }) => {
                vec![(T::Active, S::Active), (T::Intake, S::Intake)]
            }
        }
    }

    // AC: TU-02.1
    #[test]
    fn epic_every_pair() {
        let froms = [
            None,
            Some(S::Intake),
            Some(S::Slicing),
            Some(S::Active),
            Some(S::Done),
            Some(S::Blocked { from: W::Intake }),
            Some(S::Blocked { from: W::Slicing }),
            Some(S::Blocked { from: W::Active }),
        ];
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
        assert_eq!(cases, (1 + 4 + 3) * 5);
    }

    // AC: TU-02.1
    #[test]
    fn from_parts_rejects_impossible() {
        assert_eq!(S::from_parts(T::Blocked, None), None);
        assert_eq!(S::from_parts(T::Blocked, Some(T::Blocked)), None);
        assert_eq!(S::from_parts(T::Blocked, Some(T::Done)), None);
        assert_eq!(S::from_parts(T::Intake, Some(T::Intake)), None);
        for status in ALL.into_iter().chain([S::Blocked { from: W::Active }]) {
            assert_eq!(
                S::from_parts(status.state(), status.blocked_from()),
                Some(status)
            );
        }
    }
}
