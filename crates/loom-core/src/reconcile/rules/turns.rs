//! The second half of a pass: the rules said what each item asks for, as if nothing were held, and
//! here the items take their turns. What goes is decided by the holds (spec P05 §11.3), the free
//! slots and the one slicing at a time.

use super::slicing;
use super::{Later, SlicingHolder, Waiting, may_run};
use crate::fault::Place;
use crate::reconcile::Decision;
use crate::reconcile::facts::{Facts, ItemFacts, Mark, RunFact, RunOutcome};
use crate::reconcile::holds::{Findings, Gate, Leave, StepKind, asks, item_place, may_need};
use crate::reconcile::row::Rest;
use crate::reconcile::step::Step;

/// What the rules ask for, for one item.
pub(super) enum Wish {
    /// This step.
    Step(Step),
    /// This step, which starts a run.
    Start(Step),
    /// This step, which starts a slicer.
    Slicer(Step),
    /// This step, when the item gets no other.
    Otherwise(Step),
    /// Its run again, once the account's rate limit resets.
    Limited,
    /// Its run again, once it has rested.
    Rest(Rest),
}

/// An item and what the rules ask for it, in order.
pub(super) struct Turn<'a> {
    pub(super) item: &'a ItemFacts,
    pub(super) wishes: Vec<Wish>,
}

/// Lets every turn (items by key) have what may go.
pub(super) fn take<'a>(
    facts: &'a Facts,
    items: &[&'a ItemFacts],
    mut turns: Vec<Turn<'a>>,
) -> Decision {
    let mut pass = Turns {
        facts,
        items,
        slots: facts.max_runs.saturating_sub(facts.running),
        gate: Gate::new(&facts.holds, facts.now),
        steps: Vec::new(),
        slicer_started: None,
        waiting: Vec::new(),
        later: Vec::new(),
    };
    for item in items {
        pass.busy(item);
    }
    // One step a pass tries a hold, and it uses the try of every due hold it carries. So another
    // step may have the turn first: the one that finds out most about the place they share.
    while let Some(turn) = turns.first() {
        let next = if pass.tries(turn).tries_nothing() {
            0
        } else {
            let tries: Vec<Leave> = turns.iter().map(|turn| pass.tries(turn)).collect();
            pass.gate.first(&tries)
        };
        let turn = turns.remove(next);
        pass.turn(turn);
    }
    let Findings { tried, held, over } = pass.gate.findings();
    Decision {
        steps: pass.steps,
        waiting: pass.waiting,
        later: pass.later,
        tried,
        held,
        over,
    }
}

/// The turns of one pass: the steps so far, and what is left for the next ones.
struct Turns<'a, 'i> {
    facts: &'a Facts,
    /// Every item, ordered by key.
    items: &'i [&'a ItemFacts],
    /// Runs that may still start in this pass (`max_runs` less the running ones and the starts).
    slots: usize,
    /// What is held, and what this pass tries.
    gate: Gate<'a>,
    steps: Vec<Step>,
    /// The key of the epic whose slicer this pass starts.
    slicer_started: Option<String>,
    waiting: Vec<Waiting>,
    later: Vec<Later>,
}

impl Turns<'_, '_> {
    /// Tells the gate of an item whose step is in progress. With a running run that step is its
    /// start; without one nobody here knows it.
    fn busy(&mut self, item: &ItemFacts) {
        let running = |r: &RunFact| r.outcome == RunOutcome::Running;
        let kind = if item.runs.last().is_some_and(running) {
            Some(StepKind::Start)
        } else if item.in_flight {
            None
        } else {
            return;
        };
        self.gate
            .busy(kind, &may_need(item, &self.facts.places, kind));
    }

    /// What the item's step would try if it had its turn now.
    fn tries(&self, turn: &Turn<'_>) -> Leave {
        let item = turn.item;
        let may_start = || self.slots > 0 && may_run(item);
        let of = |wish: &Wish| {
            let step = match wish {
                Wish::Step(step) | Wish::Otherwise(step) => step,
                Wish::Start(step) if may_start() => step,
                Wish::Slicer(step) if may_start() && self.slicing_out(item).is_none() => step,
                Wish::Start(_) | Wish::Slicer(_) | Wish::Limited | Wish::Rest(_) => return None,
            };
            match step.kind() {
                Some(kind) => self.gate.look(kind, &self.asks(step, item)),
                None => Some(Leave::default()),
            }
        };
        turn.wishes.iter().find_map(of).unwrap_or_default()
    }

    fn turn(&mut self, turn: Turn<'_>) {
        let item = turn.item;
        let before = self.steps.len();
        for wish in turn.wishes {
            match wish {
                Wish::Step(step) => self.push(item, step),
                Wish::Start(step) => {
                    self.start(item, step);
                }
                Wish::Slicer(step) => self.start_slicer(item, step),
                Wish::Otherwise(step) if self.steps.len() == before => self.push(item, step),
                Wish::Otherwise(_) => {}
                Wish::Limited => self.limited(item),
                Wish::Rest(rest) => self.resting(item, rest),
            }
        }
    }

    /// Adds a step, unless a hold stops it.
    fn push(&mut self, item: &ItemFacts, step: Step) {
        if let Some(leave) = self.leave(item, &step) {
            self.go(leave, step);
        }
    }

    /// Adds a step that starts a run (`StartRun`, `Retry`) when the item may start one (R-d), no
    /// hold stops it and a slot is free. Returns whether it did.
    fn start(&mut self, item: &ItemFacts, step: Step) -> bool {
        if !may_run(item) {
            return false;
        }
        let Some(leave) = self.leave(item, &step) else {
            return false;
        };
        if self.slots == 0 {
            return false;
        }
        self.slots -= 1;
        self.go(leave, step);
        true
    }

    /// Adds a step that starts a slicer, as [`Turns::start`] does, unless another epic's slicing is
    /// out: then the epic waits for it.
    fn start_slicer(&mut self, epic: &ItemFacts, step: Step) {
        match self.slicing_out(epic) {
            Some(holder) if epic.mark == Mark::Ready => self.waiting.push(Waiting {
                epic: epic.item.clone(),
                holder,
            }),
            Some(_) => {}
            None => {
                if self.start(epic, step) {
                    self.slicer_started = Some(epic.item.key.clone());
                }
            }
        }
    }

    /// Another epic's slicing that is out, one that this pass starts included.
    fn slicing_out(&self, epic: &ItemFacts) -> Option<SlicingHolder> {
        slicing::holder(self.items, &epic.item).or_else(|| {
            let epic = self.slicer_started.clone()?;
            Some(SlicingHolder { epic, pr: None })
        })
    }

    fn asks(&self, step: &Step, item: &ItemFacts) -> Vec<Place> {
        asks(step, item, &self.facts.places, &self.facts.holds)
    }

    /// The one way past the holds: what the step tries, or `None` when it is held. A step that needs
    /// only the database has no kind, and nothing stops it.
    fn leave(&mut self, item: &ItemFacts, step: &Step) -> Option<Leave> {
        match step.kind() {
            Some(kind) => {
                let asked = self.asks(step, item);
                self.gate.ask(kind, &asked, &item.item.key)
            }
            None => Some(Leave::default()),
        }
    }

    fn go(&mut self, leave: Leave, step: Step) {
        self.gate.goes(leave);
        self.steps.push(step);
    }

    /// The item starts its run again once the account's limit resets: a try of the account's hold
    /// is still to come.
    fn limited(&mut self, item: &ItemFacts) {
        if may_run(item) {
            self.waits_at(Place::Claude, item);
        }
    }

    /// The item rests until a time of its own. That is its own hold's next try, and no other's: a
    /// hold elsewhere would wait up to a day for it.
    fn resting(&mut self, item: &ItemFacts, rest: Rest) {
        if may_run(item) {
            self.waits_at(item_place(item), item);
            self.later.push(Later {
                item: item.item.clone(),
                until: rest.until,
                what: rest.what,
            });
        }
    }

    /// Tells the gate that a start of `item` is still to come, and waits at `place` only. None goes
    /// now, so the leave is not used.
    fn waits_at(&mut self, place: Place, item: &ItemFacts) {
        let _unused = self.gate.ask(StepKind::Start, &[place], &item.item.key);
    }
}
