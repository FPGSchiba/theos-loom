//! Per-item single flight: an item with a step in progress gets no second step until the first
//! has finished (plan Review Focus 1). P02's idempotency keys stay the backstop; this keeps two
//! passes from doing the work twice (two runs, two pushes) in the first place.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use loom_core::run::RunId;
use loom_core::state::{ItemKind, ItemRef};
use tokio::sync::Notify;

/// An item's identity within a project: kind and key.
pub(super) type Key = (ItemKind, String);

fn key_of(item: &ItemRef) -> Key {
    (item.kind, item.key.clone())
}

/// Whether a step takes a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Takes {
    /// It starts no run, or the end of its run is stored.
    Nothing,
    /// It starts a run that is not known yet.
    ASlot,
    /// Its run has begun.
    TheSlotOf(RunId),
}

/// The items that have a step in progress.
#[derive(Debug, Default)]
pub(super) struct Flights {
    items: Mutex<HashMap<Key, Takes>>,
    /// Notified whenever an item leaves.
    left: Notify,
}

/// Holds an item in flight; dropping it lets the item have another step.
#[derive(Debug)]
pub(super) struct Flight {
    flights: Arc<Flights>,
    key: Key,
}

/// The slot of a step in flight, for whoever follows its run.
#[derive(Debug)]
pub(super) struct Slot {
    flights: Arc<Flights>,
    key: Key,
}

impl Flights {
    fn lock(&self) -> MutexGuard<'_, HashMap<Key, Takes>> {
        self.items.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Puts `item` in flight; `None` when it already is. `starts_run` marks a step that will
    /// start a run, which takes a slot until the run's end is stored.
    pub(super) fn enter(self: &Arc<Self>, item: &ItemRef, starts_run: bool) -> Option<Flight> {
        let key = key_of(item);
        let mut items = self.lock();
        if items.contains_key(&key) {
            return None;
        }
        let takes = if starts_run {
            Takes::ASlot
        } else {
            Takes::Nothing
        };
        items.insert(key.clone(), takes);
        Some(Flight {
            flights: Arc::clone(self),
            key,
        })
    }

    /// The items in flight now.
    pub(super) fn items(&self) -> HashSet<Key> {
        self.lock().keys().cloned().collect()
    }

    /// The steps in flight that take a slot, each with its run once that has begun.
    pub(super) fn starting(&self) -> Vec<Option<RunId>> {
        self.lock()
            .values()
            .filter_map(|takes| match takes {
                Takes::Nothing => None,
                Takes::ASlot => Some(None),
                Takes::TheSlotOf(run) => Some(Some(*run)),
            })
            .collect()
    }

    /// Waits until no item is in flight.
    pub(super) async fn idle(&self) {
        loop {
            let left = self.left.notified();
            tokio::pin!(left);
            left.as_mut().enable();
            if self.lock().is_empty() {
                return;
            }
            left.await;
        }
    }
}

impl Flight {
    /// The slot of this flight.
    pub(super) fn slot(&self) -> Slot {
        Slot {
            flights: Arc::clone(&self.flights),
            key: self.key.clone(),
        }
    }
}

impl Slot {
    fn takes(&self, now: Takes) {
        if let Some(takes) = self.flights.lock().get_mut(&self.key) {
            *takes = now;
        }
    }

    /// The step's run has begun; the driver tells from now on whether it works.
    pub(super) fn run_begins(&self, run: RunId) {
        self.takes(Takes::TheSlotOf(run));
    }

    /// The end of the step's run is stored. What the step does after that takes no slot.
    pub(super) fn run_ended(&self) {
        self.takes(Takes::Nothing);
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.flights.lock().remove(&self.key);
        self.flights.left.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(key: &str) -> ItemRef {
        ItemRef {
            project: "p".into(),
            kind: ItemKind::Story,
            key: key.into(),
            component: "c".into(),
            epic: None,
        }
    }

    #[test]
    fn an_item_in_flight_cannot_enter_again_until_it_leaves() {
        let flights = Arc::new(Flights::default());
        let first = flights.enter(&item("A-1"), true);
        assert!(first.is_some());
        assert!(flights.enter(&item("A-1"), false).is_none());
        let second = flights.enter(&item("A-2"), false);
        assert!(second.is_some());
        assert_eq!((flights.items().len(), flights.starting().len()), (2, 1));
        drop(first);
        assert!(flights.enter(&item("A-1"), false).is_some());
    }

    // AC: TU-05.4
    #[test]
    fn a_step_takes_a_slot_until_the_end_of_its_run_is_stored() {
        let flights = Arc::new(Flights::default());
        let Some(flight) = flights.enter(&item("A-1"), true) else {
            panic!("the item is free");
        };
        let (slot, run) = (flight.slot(), RunId::new());
        assert_eq!(flights.starting(), [None]);
        slot.run_begins(run);
        assert_eq!(flights.starting(), [Some(run)]);
        slot.run_ended();
        assert_eq!(flights.starting(), []);
        assert_eq!(flights.items().len(), 1, "its step goes on");
        // What is told late finds no flight to change.
        drop(flight);
        slot.run_begins(run);
        assert_eq!(flights.starting(), []);
    }

    #[tokio::test]
    async fn idle_returns_when_the_last_item_leaves() {
        let flights = Arc::new(Flights::default());
        flights.idle().await;
        let flight = flights.enter(&item("A-1"), false);
        let waiting = tokio::spawn({
            let flights = Arc::clone(&flights);
            async move { flights.idle().await }
        });
        drop(flight);
        assert!(waiting.await.is_ok());
    }
}
