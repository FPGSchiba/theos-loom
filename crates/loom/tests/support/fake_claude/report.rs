//! What a run was given and did, for the test to read (`FAKE_CLAUDE_REPORT`).

use std::path::Path;

use loom_core::kit::{Brief, Role};
use serde_json::{Map, Value, json};

/// The report of one run.
pub struct Report {
    value: Map<String, Value>,
    steps: Vec<String>,
}

impl Report {
    /// What the run was given.
    pub fn new(role: Role, args: &[String], prompt: &str, brief: &Brief) -> Self {
        let env: Map<String, Value> = std::env::vars()
            .filter(|(name, _)| name.starts_with("LOOM_"))
            .map(|(name, value)| (name, Value::String(value)))
            .collect();
        let cwd = std::env::current_dir().map(|d| d.display().to_string());
        let mut files = Vec::new();
        collect(Path::new(&brief.plan_root), Path::new(""), &mut files);
        files.sort();
        let mut value = Map::new();
        value.insert("role".to_owned(), json!(role.to_string()));
        value.insert("args".to_owned(), json!(args));
        value.insert("prompt".to_owned(), json!(prompt));
        value.insert("cwd".to_owned(), json!(cwd.unwrap_or_default()));
        value.insert("env".to_owned(), Value::Object(env));
        value.insert("plan_files".to_owned(), json!(files));
        Self {
            value,
            steps: Vec::new(),
        }
    }

    /// Notes that a step was done.
    pub fn step(&mut self, name: &str) {
        self.steps.push(name.to_owned());
    }

    /// Notes a fact about the run.
    pub fn set(&mut self, name: &str, value: impl Into<Value>) {
        self.value.insert(name.to_owned(), value.into());
    }

    /// Writes the report to the file `FAKE_CLAUDE_REPORT` names, if it names one.
    pub fn write(&mut self) -> Result<(), String> {
        let Ok(path) = std::env::var("FAKE_CLAUDE_REPORT") else {
            return Ok(());
        };
        self.value.insert("steps".to_owned(), json!(self.steps));
        std::fs::write(&path, Value::Object(self.value.clone()).to_string())
            .map_err(|e| format!("{path}: {e}"))
    }
}

/// The files under `root/dir`, relative to `root`, with `/` separators.
fn collect(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(root.join(dir)) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let rel = dir.join(entry.file_name());
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            collect(root, &rel, out);
        } else {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}
