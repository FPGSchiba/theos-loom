//! The script of a run (`FAKE_CLAUDE_SCRIPT`): a JSON file, so a test changes it between runs.
//!
//! ```json
//! {"fail": false, "skip": ["design_approval"], "builder_check": "Nothing important left."}
//! ```
//!
//! `fail_first` makes the first runs of a role fail, by role name: `{"fail_first": {"refiner": 1}}`
//! fails the refiner's first run and lets its second pass. The runs are counted in a file beside
//! the script, so a test needs no change of the script between runs.
//!
//! Steps a role can skip, by name: refiner `question`, `builder_check`, `design_approval`,
//! `plan_approval`, `commit`; implementer `tests`, `dispatches`, `commit`, `push`, `pr`;
//! slicer `stories`, `commit`.

use std::collections::BTreeMap;

use serde::Deserialize;

/// What a test tells the fake to do.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Script {
    /// Exit 1 before doing anything.
    pub fail: bool,
    /// The steps to leave out.
    pub skip: Vec<String>,
    /// How many of the first runs of a role fail, by role name.
    pub fail_first: BTreeMap<String, u32>,
    /// The final answer of the refiner's builder check; the stand-in approves a design whose
    /// check says "nothing important left" (the default).
    pub builder_check: Option<String>,
    /// The branch the pull request goes into; `main` by default.
    pub base: Option<String>,
}

impl Script {
    /// The script `FAKE_CLAUDE_SCRIPT` names; the happy path when it is not set.
    pub fn load() -> Result<Self, String> {
        let Ok(path) = std::env::var("FAKE_CLAUDE_SCRIPT") else {
            return Ok(Self::default());
        };
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{path}: {e}"))?;
        serde_json::from_str(&text).map_err(|e| format!("{path}: {e}"))
    }

    /// Whether this run of `role` is one of the first it fails: counts the run in a file beside
    /// the script (`FAKE_CLAUDE_SCRIPT` + `.runs-<role>`).
    pub fn fails_first(&self, role: &str) -> Result<bool, String> {
        let (Some(&wanted), Ok(script)) = (
            self.fail_first.get(role),
            std::env::var("FAKE_CLAUDE_SCRIPT"),
        ) else {
            return Ok(false);
        };
        let counter = format!("{script}.runs-{role}");
        let before: u32 = std::fs::read_to_string(&counter)
            .ok()
            .and_then(|t| t.trim().parse().ok())
            .unwrap_or(0);
        std::fs::write(&counter, (before + 1).to_string())
            .map_err(|e| format!("{counter}: {e}"))?;
        Ok(before < wanted)
    }

    /// Whether the run does the step `name`.
    pub fn does(&self, name: &str) -> bool {
        !self.skip.iter().any(|s| s == name)
    }
}
