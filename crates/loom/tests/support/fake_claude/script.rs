//! The script of a run (`FAKE_CLAUDE_SCRIPT`): a JSON file, so a test changes it between runs.
//!
//! ```json
//! {"fail": false, "skip": ["design_approval"], "builder_check": "Nothing important left."}
//! ```
//!
//! Steps a role can skip, by name: refiner `question`, `builder_check`, `design_approval`,
//! `plan_approval`, `commit`; implementer `tests`, `dispatches`, `commit`, `push`, `pr`;
//! slicer `stories`, `commit`.

use serde::Deserialize;

/// What a test tells the fake to do.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Script {
    /// Exit 1 before doing anything.
    pub fail: bool,
    /// The steps to leave out.
    pub skip: Vec<String>,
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

    /// Whether the run does the step `name`.
    pub fn does(&self, name: &str) -> bool {
        !self.skip.iter().any(|s| s == name)
    }
}
