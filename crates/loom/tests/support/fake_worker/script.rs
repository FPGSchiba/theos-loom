//! The script of a run (`FAKE_CLAUDE_SCRIPT`): a JSON file, so a test changes it between runs.
//!
//! ```json
//! {"fail": false, "skip": ["design_approval"], "builder_check": "Nothing important left."}
//! ```
//!
//! `fail_first` makes the first runs of a role fail, by role name: `{"fail_first": {"refiner": 1}}`
//! fails the refiner's first run and lets its second pass. `fail_after_first` does the same, but
//! the run does all its work first (an implementer pushes and opens its pull request) and fails
//! at its end. The runs are counted in files beside the script, so a test needs no change of the
//! script between runs.
//!
//! `break_clone_first` does the same for a worker that leaves its clone detached from the story
//! branch after its work, so that the capture of the clone fails (and the run still completes).
//!
//! `push_first` does it for a worker that pushes its branch itself after its work (the refiner should
//! not), and `rewrite_first` for one that then amends its last commit, so that its head is on another
//! line than what is on the remote.
//!
//! `person_first` does it for a person who pushes a commit of theirs to the run's branch while the run
//! is going, after what the run pushed itself.
//!
//! `hostile` leaves the clone armed after the work with every way into whoever runs git in it
//! next (see `hostile.rs`): `{"hostile": {"markers": "<dir>", "borrowed": "<objects dir>",
//! "secret_log": "<file>"}}`. Every trap writes a marker file into `markers` when it runs.
//!
//! `commit_files` writes files (clone-relative path to text) after the role's work and commits
//! them: a worker that changes more than its role should.
//!
//! `asks` is a question that an implementer or a slicer asks the decider after its work (a refiner asks
//! by itself).
//!
//! `last_lines` are lines of the transcript that a run prints after its work, before it exits 1: how the
//! CLI says that the plan's limit is reached or that the API is away.
//!
//! `first_lines` are lines that a run prints before it does anything, and then it exits 1: the CLI gave up
//! before the model said a word.
//!
//! `close_folder` names an untracked folder to leave in the clone that its owner may not enter.
//!
//! Steps a role can skip, by name: refiner `question`, `builder_check`, `design_approval`,
//! `plan_approval`, `commit`; implementer `tests`, `dispatches`, `commit`, `push`, `pr`;
//! slicer `stories`, `commit`.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Deserialize;

/// What a test tells the fake to do.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Script {
    /// Exit 1 before doing anything.
    pub fail: bool,
    /// Never end by itself; says so in the file `FAKE_CLAUDE_SCRIPT` + `.hanging`.
    pub hang: bool,
    /// The steps to leave out.
    pub skip: Vec<String>,
    /// How many of the first runs of a role fail, by role name.
    pub fail_first: BTreeMap<String, u32>,
    /// How many of the first runs of a role fail after doing their work, by role name.
    pub fail_after_first: BTreeMap<String, u32>,
    /// How many of the first runs of a role leave their clone off the story branch at the end.
    pub break_clone_first: BTreeMap<String, u32>,
    /// How many of the first runs of a role push their branch after their work.
    pub push_first: BTreeMap<String, u32>,
    /// How many of the first runs of a role amend their last commit at the end, after any push.
    pub rewrite_first: BTreeMap<String, u32>,
    /// During how many of the first runs of a role a person pushes to the run's branch.
    pub person_first: BTreeMap<String, u32>,
    /// Files the run writes and commits after its work, by clone-relative path.
    pub commit_files: BTreeMap<String, String>,
    /// The final answer of the refiner's builder check; the stand-in approves a design whose
    /// check says "nothing important left" (the default).
    pub builder_check: Option<String>,
    /// The branch the pull request goes into; `main` by default.
    pub base: Option<String>,
    /// The head the pull request says it has, instead of the branch's.
    pub pr_head: Option<String>,
    /// While the implementer works somebody pushes to `main`, and the worker merges it into its
    /// branch before it pushes.
    pub main_moves: bool,
    /// A question for the decider after the work, whatever the role.
    pub asks: Option<String>,
    /// The last lines of the transcript of a run that then fails.
    pub last_lines: Vec<serde_json::Value>,
    /// The first lines of the transcript of a run that then fails without doing anything.
    pub first_lines: Vec<serde_json::Value>,
    /// The clone-relative name of a folder to leave that nobody may enter.
    pub close_folder: Option<String>,
    /// Leave the clone hostile after the work.
    pub hostile: Option<Hostile>,
}

/// Where a hostile clone's traps point (all on the host, outside the clone).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hostile {
    /// The folder every trap writes its marker file into.
    pub markers: PathBuf,
    /// The object folder of another repository, for `objects/info/alternates`.
    pub borrowed: PathBuf,
    /// A file the clone's skills log links to.
    pub secret_log: PathBuf,
    /// A shell line that the `fsmonitor` trap runs first. It needs no file of the clone or the host,
    /// so it runs wherever git reads the clone, the capture's sandbox included.
    #[serde(default)]
    pub inside: String,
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

    /// Waits for whoever kills the run, when the script says so.
    pub fn hang(&self) -> Result<(), String> {
        let Ok(script) = std::env::var("FAKE_CLAUDE_SCRIPT") else {
            return Ok(());
        };
        if !self.hang {
            return Ok(());
        }
        std::fs::write(format!("{script}.hanging"), "").map_err(|e| e.to_string())?;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(60));
        }
    }

    /// Whether this run of `role` is one of the first it fails: counts the run in a file beside
    /// the script (`FAKE_CLAUDE_SCRIPT` + `.runs-<role>`).
    pub fn fails_first(&self, role: &str) -> Result<bool, String> {
        counted(&self.fail_first, role, "runs")
    }

    /// Whether this run of `role` is one of the first that fail after their work: counted like
    /// [`Script::fails_first`], in `FAKE_CLAUDE_SCRIPT` + `.late-<role>`.
    pub fn fails_after_first(&self, role: &str) -> Result<bool, String> {
        counted(&self.fail_after_first, role, "late")
    }

    /// Whether this run of `role` is one of the first that leave their clone off the story branch:
    /// counted like [`Script::fails_first`], in `FAKE_CLAUDE_SCRIPT` + `.broken-<role>`.
    pub fn breaks_clone_first(&self, role: &str) -> Result<bool, String> {
        counted(&self.break_clone_first, role, "broken")
    }

    /// Whether this run of `role` is one of the first that push their branch themselves: counted
    /// like [`Script::fails_first`], in `FAKE_CLAUDE_SCRIPT` + `.pushed-<role>`.
    pub fn pushes_first(&self, role: &str) -> Result<bool, String> {
        counted(&self.push_first, role, "pushed")
    }

    /// Whether this run of `role` is one of the first that amend their last commit at the end:
    /// counted like [`Script::fails_first`], in `FAKE_CLAUDE_SCRIPT` + `.rewritten-<role>`.
    pub fn rewrites_first(&self, role: &str) -> Result<bool, String> {
        counted(&self.rewrite_first, role, "rewritten")
    }

    /// Whether a person pushes to the branch during this run of `role`: counted like
    /// [`Script::fails_first`], in `FAKE_CLAUDE_SCRIPT` + `.person-<role>`.
    pub fn person_pushes_first(&self, role: &str) -> Result<bool, String> {
        counted(&self.person_first, role, "person")
    }

    /// Whether the run does the step `name`.
    pub fn does(&self, name: &str) -> bool {
        !self.skip.iter().any(|s| s == name)
    }
}

/// Counts this run of `role` in the file `FAKE_CLAUDE_SCRIPT` + `.<what>-<role>`; whether it is one
/// of the first `counts[role]`.
fn counted(counts: &BTreeMap<String, u32>, role: &str, what: &str) -> Result<bool, String> {
    let (Some(&wanted), Ok(script)) = (counts.get(role), std::env::var("FAKE_CLAUDE_SCRIPT"))
    else {
        return Ok(false);
    };
    let counter = format!("{script}.{what}-{role}");
    let before: u32 = std::fs::read_to_string(&counter)
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0);
    std::fs::write(&counter, (before + 1).to_string()).map_err(|e| format!("{counter}: {e}"))?;
    Ok(before < wanted)
}
