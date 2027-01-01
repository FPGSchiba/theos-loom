//! The one filter between what the rules want and what starts (spec P05 §11.3).
//!
//! No step that needs a held place goes, whatever its kind, except the try itself: a step of the
//! hold's own kind once its next try is due, one a pass. A try is stopped only by holds that are not
//! due yet, so two kinds that hold each other's places never wait for each other for ever.

use super::{Hold, StepKind};
use crate::fault::Place;

/// The holds of one pass, and what became of each.
pub(in crate::reconcile) struct Gate<'a> {
    holds: Vec<Watched<'a>>,
    now: i64,
    held: Vec<(Place, StepKind, String)>,
}

/// One hold during a pass.
#[derive(Clone, Copy)]
struct Watched<'a> {
    hold: &'a Hold,
    /// A step of this pass tries it, so no second one does.
    tried: bool,
    /// Something may still try it, now or later: it is not over.
    wanted: bool,
}

/// A step that may go: the holds it tries. [`Gate::goes`] takes it back when the step goes.
#[derive(Debug, Default, PartialEq, Eq)]
pub(in crate::reconcile) struct Leave(Vec<usize>);

/// What a pass found out about its holds; `Decision` tells what each field means.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::reconcile) struct Findings {
    pub(in crate::reconcile) tried: Vec<(Place, StepKind)>,
    pub(in crate::reconcile) held: Vec<(Place, StepKind, String)>,
    pub(in crate::reconcile) over: Vec<(Place, StepKind)>,
}

impl<'a> Gate<'a> {
    pub(in crate::reconcile) fn new(holds: &'a [Hold], now: i64) -> Self {
        let watch = |hold| Watched {
            hold,
            tried: false,
            wanted: false,
        };
        Self {
            holds: holds.iter().map(watch).collect(),
            now,
            held: Vec::new(),
        }
    }

    /// Whether a step of `kind` that needs `needs` may go. One that may not is noted as held back by
    /// every hold on a place it needs.
    pub(in crate::reconcile) fn ask(
        &mut self,
        kind: StepKind,
        needs: &[Place],
        item: &str,
    ) -> Option<Leave> {
        let mut needed = Vec::new();
        for (n, watched) in self.holds.iter_mut().enumerate() {
            if needs.contains(&watched.hold.place) {
                watched.wanted |= watched.hold.kind == kind;
                needed.push(n);
            }
        }
        if needed.is_empty() {
            return Some(Leave::default());
        }
        let mut tries = Vec::new();
        let mut stopped = false;
        for &n in &needed {
            let Watched { hold, tried, .. } = self.holds[n];
            stopped |= hold.next_try.is_none_or(|at| at > self.now);
            if hold.kind == kind {
                stopped |= tried;
                tries.push(n);
            }
        }
        if !stopped && !tries.is_empty() {
            return Some(Leave(tries));
        }
        for n in needed {
            let Hold { place, kind, .. } = self.holds[n].hold;
            let held = (place.clone(), *kind, item.to_owned());
            if !self.held.contains(&held) {
                self.held.push(held);
            }
        }
        None
    }

    /// The step goes: it is this pass's try of its holds.
    pub(in crate::reconcile) fn goes(&mut self, leave: Leave) {
        for n in leave.0 {
            self.holds[n].tried = true;
        }
    }

    /// An item is busy with a step nobody knows here. It may be the try of any hold on a place the
    /// item may need, so none of those is over.
    pub(in crate::reconcile) fn busy(&mut self, may_need: &[Place]) {
        for watched in &mut self.holds {
            watched.wanted |= may_need.contains(&watched.hold.place);
        }
    }

    pub(in crate::reconcile) fn findings(self) -> Findings {
        let which = |keep: fn(&Watched<'_>) -> bool| {
            let kept = self.holds.iter().filter(|w| keep(w));
            kept.map(|w| (w.hold.place.clone(), w.hold.kind)).collect()
        };
        Findings {
            tried: which(|w| w.tried),
            over: which(|w| !w.wanted && w.hold.kind != StepKind::Poll),
            held: self.held,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reconcile::tests::{hold, repository};
    use StepKind::{Settle, Start};

    /// The time of every pass here.
    const NOW: i64 = 1000;

    fn repo() -> Place {
        repository("o/c")
    }

    fn start() -> [Place; 3] {
        [Place::Host, Place::Claude, repo()]
    }

    /// What a `Settle` needs by spec §11.2: the host and its repository.
    fn settle() -> [Place; 2] {
        [Place::Host, repo()]
    }

    /// Asks for a step and lets it go when it may; whether it went.
    fn goes(gate: &mut Gate<'_>, kind: StepKind, needs: &[Place], item: &str) -> bool {
        let leave = gate.ask(kind, needs, item);
        let may = leave.is_some();
        if let Some(leave) = leave {
            gate.goes(leave);
        }
        may
    }

    // AC: TU-05.4
    #[test]
    fn a_settle_hold_that_is_not_due_stops_every_start_a_due_try_too() {
        let holds = [
            hold(Place::Host, Settle, Some(NOW + 1)),
            hold(repo(), Start, Some(NOW)),
        ];
        let mut gate = Gate::new(&holds, NOW);
        // A start that tries nothing, and one that would be the due try of the repository's hold.
        assert!(!goes(&mut gate, Start, &[Place::Host, Place::Claude], "S1"));
        assert!(!goes(&mut gate, Start, &start(), "S2"));
        let got = gate.findings();
        assert_eq!(got.tried, []);
        assert_eq!(
            got.held,
            [
                (Place::Host, Settle, "S1".to_owned()),
                (Place::Host, Settle, "S2".to_owned()),
                (repo(), Start, "S2".to_owned()),
            ]
        );
    }

    // AC: TU-05.4
    #[test]
    fn a_due_start_hold_and_a_due_settle_hold_are_both_tried_in_one_pass() {
        let holds = [
            hold(Place::Host, Start, Some(NOW)),
            hold(repo(), Settle, Some(NOW)),
        ];
        for start_first in [true, false] {
            let mut gate = Gate::new(&holds, NOW);
            if start_first {
                assert!(goes(&mut gate, Start, &start(), "S1"));
                assert!(goes(&mut gate, Settle, &settle(), "S2"));
            } else {
                assert!(goes(&mut gate, Settle, &settle(), "S2"));
                assert!(goes(&mut gate, Start, &start(), "S1"));
            }
            // One try of each, whoever comes next.
            assert!(!goes(&mut gate, Start, &start(), "S3"));
            assert!(!goes(&mut gate, Settle, &settle(), "S4"));
            let got = gate.findings();
            assert_eq!(got.tried, [(Place::Host, Start), (repo(), Settle)]);
            assert_eq!(got.over, []);
        }
    }

    // AC: TU-05.4
    #[test]
    fn a_due_hold_is_tried_by_its_own_kind_only() {
        let holds = [hold(Place::Host, Settle, Some(NOW))];
        let mut gate = Gate::new(&holds, NOW);
        assert!(!goes(&mut gate, Start, &start(), "S1"));
        assert!(goes(&mut gate, Settle, &settle(), "S2"));
        let got = gate.findings();
        assert_eq!(got.tried, [(Place::Host, Settle)]);
        assert_eq!(got.held, [(Place::Host, Settle, "S1".to_owned())]);
    }

    // A start that finds no free slot has tried nothing.
    // AC: TU-05.4
    #[test]
    fn a_step_that_may_go_and_does_not_uses_no_try() {
        let holds = [hold(Place::Host, Start, Some(NOW))];
        let mut gate = Gate::new(&holds, NOW);
        assert!(gate.ask(Start, &start(), "S1").is_some());
        let got = gate.findings();
        assert_eq!(got.tried, []);
        assert_eq!(got.over, [], "its step is still due");
    }
}
