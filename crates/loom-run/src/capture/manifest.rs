//! `capture.json`: what `loom kit capture` made, in one small file.

use loom_core::run::RunId;
use serde::{Deserialize, Serialize};

/// The version of the manifest's format.
pub const FORMAT: u32 = 1;

/// What happened to one log of the clone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LogState {
    /// Copied whole.
    Present,
    /// Copied up to the size cap, cut at the last full line.
    Cut,
    /// Not copied: missing, or not a regular file.
    Absent,
}

/// One log of the clone and what became of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    /// The log's file name, e.g. `dispatches.jsonl`; the copy is `logs/<name>`.
    pub name: String,
    /// What became of it.
    pub state: LogState,
}

/// The manifest `loom kit capture` writes as `capture.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// [`FORMAT`].
    pub format: u32,
    /// The run captured.
    pub run: RunId,
    /// The base commit: the bundle's prerequisite.
    pub base: String,
    /// The clone's `HEAD` (`refs/loom/head` in the bundle).
    pub head: String,
    /// The snapshot commit of the work tree (`refs/loom/snapshot` in the bundle).
    pub snapshot: String,
    /// The logs, in a fixed order.
    pub logs: Vec<LogEntry>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_round_trips_through_json() {
        let manifest = Manifest {
            format: FORMAT,
            run: RunId::new(),
            base: "a".repeat(40),
            head: "b".repeat(40),
            snapshot: "c".repeat(40),
            logs: vec![
                LogEntry {
                    name: "dispatches.jsonl".into(),
                    state: LogState::Present,
                },
                LogEntry {
                    name: "skills.jsonl".into(),
                    state: LogState::Cut,
                },
                LogEntry {
                    name: "ask-decider.jsonl".into(),
                    state: LogState::Absent,
                },
            ],
        };
        let text = serde_json::to_string(&manifest).unwrap();
        assert!(text.contains(r#""state":"cut""#), "{text}");
        assert_eq!(serde_json::from_str::<Manifest>(&text).unwrap(), manifest);
    }
}
