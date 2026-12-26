//! Per-item single flight: an item with a step in progress gets no second step until the first
//! has finished (plan Review Focus 1). P02's idempotency keys stay the backstop; this keeps two
//! passes from doing the work twice (two runs, two pushes) in the first place.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};

use loom_core::state::{ItemKind, ItemRef};
use tokio::sync::Notify;

/// An item's identity within a project: kind and key.
pub(super) type Key = (ItemKind, String);

fn key_of(item: &ItemRef) -> Key {
    (item.kind, item.key.clone())
}

/// The items that have a step in progress.
#[derive(Debug, Default)]
pub(super) struct Flights {
    /// Each item in flight, and whether its step starts a run.
    items: Mutex<HashMap<Key, bool>>,
    /// Notified whenever an item leaves.
    left: Notify,
}

/// The items in flight at one moment.
#[derive(Debug)]
pub(super) struct InFlight {
    /// Every one of them.
    pub(super) items: HashSet<Key>,
    /// Those whose step opens a run record.
    pub(super) starting: HashSet<Key>,
}

/// Holds an item in flight; dropping it lets the item have another step.
#[derive(Debug)]
pub(super) struct Flight {
    flights: Arc<Flights>,
    key: Key,
}

impl Flights {
    /// Puts `item` in flight; `None` when it already is. `starts_run` marks a step that will
    /// open a run record, which the pass counts against `max_runs` until the record exists.
    pub(super) fn enter(self: &Arc<Self>, item: &ItemRef, starts_run: bool) -> Option<Flight> {
        let key = key_of(item);
        let mut items = self.items.lock().unwrap_or_else(PoisonError::into_inner);
        if items.contains_key(&key) {
            return None;
        }
        items.insert(key.clone(), starts_run);
        Some(Flight {
            flights: Arc::clone(self),
            key,
        })
    }

    /// The items in flight now, and those of them whose step opens a run record.
    pub(super) fn now(&self) -> InFlight {
        let items = self.items.lock().unwrap_or_else(PoisonError::into_inner);
        InFlight {
            items: items.keys().cloned().collect(),
            starting: items
                .iter()
                .filter(|(_, starts)| **starts)
                .map(|(key, _)| key.clone())
                .collect(),
        }
    }

    /// Waits until no item is in flight.
    pub(super) async fn idle(&self) {
        loop {
            let left = self.left.notified();
            tokio::pin!(left);
            left.as_mut().enable();
            if self
                .items
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty()
            {
                return;
            }
            left.await;
        }
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        self.flights
            .items
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.key);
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
        let now = flights.now();
        assert_eq!((now.items.len(), now.starting.len()), (2, 1));
        drop(first);
        assert!(flights.enter(&item("A-1"), false).is_some());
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
