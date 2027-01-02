//! Holds (spec P05 §11.3): a place that a step found broken is held until a try of the same kind
//! of step gets past it. This module has the kinds, the record of a hold and how long is waited;
//! `needs` maps each step to its places, and `gate` holds steps back or lets them through.

mod gate;
mod needs;

use std::fmt;
use std::str::FromStr;

use thiserror::Error;

use crate::fault::Place;

pub(super) use gate::{Findings, Gate, Leave};
pub use needs::{Places, needs, touches};
pub(super) use needs::{asks, item_place, may_need};

/// The longest gap between two tries: 15 minutes.
pub const MAX_GAP_SECS: u64 = 15 * 60;

const HOUR: u64 = 60 * 60;

/// The kind of a step, for holds: only a step of the kind that failed tries again, and only it
/// ends the hold (spec §11.3). The text ([`fmt::Display`], read back by [`FromStr`]) is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StepKind {
    /// Polling the planning repository.
    Poll,
    /// An epic's or story's intake.
    Intake,
    /// Starting a run, a retry too.
    Start,
    /// What is missing between the end of a run and its verdict.
    Settle,
    /// What follows a verdict, and closing the run.
    Finish,
    /// A slicing pull request: its review and its merge.
    SlicingPr,
    /// Reading a story's pull request state.
    PrState,
}

impl StepKind {
    /// Every kind, in the order of the spec.
    pub const ALL: [Self; 7] = [
        Self::Poll,
        Self::Intake,
        Self::Start,
        Self::Settle,
        Self::Finish,
        Self::SlicingPr,
        Self::PrState,
    ];

    /// The stored text.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Poll => "poll",
            Self::Intake => "intake",
            Self::Start => "start",
            Self::Settle => "settle",
            Self::Finish => "finish",
            Self::SlicingPr => "slicing-pr",
            Self::PrState => "pr-state",
        }
    }
}

impl fmt::Display for StepKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The text is no kind of step.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{0}` is no kind of step")]
pub struct StepKindParseError(String);

impl FromStr for StepKind {
    type Err = StepKindParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.as_str() == text)
            .ok_or_else(|| StepKindParseError(text.to_owned()))
    }
}

/// A place that is held back, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    /// The store's number of it. A place that breaks again after its hold ended gets another one.
    pub id: i64,
    /// How often a step has failed at the place since the hold began, whether it was a try of it or not.
    /// With `id` it tells whether the hold is still the one that somebody read.
    pub failures: u32,
    /// The place that is broken.
    pub place: Place,
    /// The kind of step that failed, the only one that tries again.
    pub kind: StepKind,
    /// What happened at the last failure; cut by `Fault::new` already.
    pub what: String,
    /// When the first failure was, as Unix seconds.
    pub since: i64,
    /// How many failures, from 1, as the gaps count them: after the first one only a try's.
    pub tries: u32,
    /// When the next try is due, as Unix seconds; `None` waits for a restart.
    pub next_try: Option<i64>,
    /// The items (keys) the hold holds back, as the last pass saw them.
    pub holds_back: Vec<String>,
}

/// The seconds until the next try after `tries` failures: one `poll` interval, doubling, at most
/// 15 minutes. `tries` of 0 is read as 1.
#[must_use]
pub fn gap(tries: u32, poll: u64) -> u64 {
    let doublings = tries.saturating_sub(1).min(32);
    poll.saturating_mul(1 << doublings).min(MAX_GAP_SECS)
}

/// The seconds an item waits after its last run when Loom ended `row` runs in a row after their
/// worker had begun to work (spec §11.5): none after the first two, then an hour, doubling, at most
/// a day.
#[must_use]
pub fn row_wait(row: usize) -> u64 {
    let Some(doublings) = row.checked_sub(3) else {
        return 0;
    };
    // Past the fifth doubling it is a day anyway.
    (HOUR << doublings.min(5)).min(24 * HOUR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_reads_back_from_its_text() {
        for kind in StepKind::ALL {
            assert_eq!(kind.to_string().parse::<StepKind>(), Ok(kind));
        }
        assert!("Start".parse::<StepKind>().is_err());
        assert!("".parse::<StepKind>().is_err());
    }

    #[test]
    fn the_gap_is_one_poll_interval_doubling_up_to_fifteen_minutes() {
        let gaps: Vec<u64> = (1..=7).map(|tries| gap(tries, 60)).collect();
        assert_eq!(gaps, [60, 120, 240, 480, 900, 900, 900]);
        assert_eq!(gap(0, 60), 60);
        assert_eq!(gap(u32::MAX, 60), 900);
        assert_eq!(gap(3, u64::MAX), 900);
    }

    // AC: TU-05.4
    #[test]
    fn the_wait_after_a_row_grows_from_an_hour_to_a_day() {
        let hours: Vec<u64> = (1..=9).map(|row| row_wait(row) / 3600).collect();
        assert_eq!(hours, [0, 0, 1, 2, 4, 8, 16, 24, 24]);
        assert_eq!(row_wait(0), 0);
        assert_eq!(row_wait(2), 0);
        assert_eq!(row_wait(3), 3600);
        assert_eq!(row_wait(usize::MAX), 24 * 3600);
    }
}
