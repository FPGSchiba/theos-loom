//! The fake CLI's own lines (`fake_report`, `fake_request`, ...) among a run's events.
#![cfg(test)]

use loom_core::run::RunEvent;
use serde_json::Value;

/// The fake's first line of type `kind` (`fake_report`, `fake_request`, ...), as JSON.
pub fn fake_line(events: &[RunEvent], kind: &str) -> Value {
    events
        .iter()
        .find_map(|event| match event {
            RunEvent::Unknown { raw } => serde_json::from_str::<Value>(raw)
                .ok()
                .filter(|value| value["type"] == kind),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {kind} line in {events:#?}"))
}
