//! `capture.json`: what `loom kit capture` made, in one small file.

use loom_core::run::RunId;
use serde::{Deserialize, Serialize};

/// The version of the manifest's format.
pub const FORMAT: u32 = 1;
/// The ref of the clone's `HEAD` in the bundle.
pub const HEAD_REF: &str = "refs/loom/head";
/// The ref of the work tree's snapshot in the bundle.
pub const SNAPSHOT_REF: &str = "refs/loom/snapshot";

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
    /// The clone's `HEAD` ([`HEAD_REF`] in the bundle).
    pub head: String,
    /// The snapshot commit of the work tree ([`SNAPSHOT_REF`] in the bundle).
    pub snapshot: String,
    /// The logs, in a fixed order.
    pub logs: Vec<LogEntry>,
}

impl Manifest {
    /// Checks that the manifest is one this Loom reads and agrees with the run: [`FORMAT`], the
    /// run `run`, the base `base`, shas for head and snapshot, and each log of
    /// [`LOGS`](super::LOGS) at most once. That the bundle holds these shas is checked when it is
    /// fetched (`loom::inspect`).
    ///
    /// # Errors
    /// What does not agree, as a message.
    pub fn check(&self, run: RunId, base: &str) -> Result<(), String> {
        if self.format != FORMAT {
            return Err(format!("format {} is not {FORMAT}", self.format));
        }
        if self.run != run {
            return Err(format!("it names run {}, not {run}", self.run));
        }
        if self.base != base {
            return Err(format!("its base {:?} is not {base}", self.base));
        }
        for (what, sha) in [("head", &self.head), ("snapshot", &self.snapshot)] {
            if !is_sha(sha) {
                return Err(format!("its {what} {sha:?} is not a sha"));
            }
        }
        let mut seen = Vec::new();
        for log in &self.logs {
            if !super::LOGS.contains(&log.name.as_str()) || seen.contains(&&log.name) {
                return Err(format!("it names the log {:?}", log.name));
            }
            seen.push(&log.name);
        }
        Ok(())
    }
}

/// Whether `text` is a full object name: 40 (SHA-1) or 64 (SHA-256) lower-case hex digits.
#[must_use]
pub fn is_sha(text: &str) -> bool {
    matches!(text.len(), 40 | 64)
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(run: RunId) -> Manifest {
        Manifest {
            format: FORMAT,
            run,
            base: "a".repeat(40),
            head: "b".repeat(40),
            snapshot: "c".repeat(64),
            logs: vec![LogEntry {
                name: "dispatches.jsonl".into(),
                state: LogState::Present,
            }],
        }
    }

    #[test]
    fn a_manifest_of_the_run_passes_its_check() {
        let run = RunId::new();
        assert_eq!(manifest(run).check(run, &"a".repeat(40)), Ok(()));
    }

    /// One way a manifest can be wrong.
    type Change = fn(&mut Manifest);

    #[test]
    fn a_manifest_that_disagrees_fails_its_check() {
        let run = RunId::new();
        let base = "a".repeat(40);
        let cases: [(&str, Change); 7] = [
            ("format", |m| m.format = 2),
            ("run", |m| m.run = RunId::new()),
            ("base", |m| m.base = "d".repeat(40)),
            ("head", |m| m.head = "HEAD".into()),
            ("snapshot", |m| m.snapshot = "C".repeat(40)),
            ("log", |m| m.logs[0].name = "../x".into()),
            ("log", |m| {
                let again = m.logs[0].clone();
                m.logs.push(again);
            }),
        ];
        for (what, change) in cases {
            let mut bad = manifest(run);
            change(&mut bad);
            let err = bad.check(run, &base).expect_err(what);
            assert!(err.contains(what), "{what}: {err}");
        }
    }

    #[test]
    fn a_sha_is_40_or_64_lower_hex_digits() {
        assert!(is_sha(&"0123456789abcdef".repeat(4)[..40]));
        assert!(is_sha(&"f".repeat(64)));
        for bad in ["", "abc", &"A".repeat(40), &"g".repeat(40), &"a".repeat(41)] {
            assert!(!is_sha(bad), "{bad}");
        }
    }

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
