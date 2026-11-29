//! The hook JSON the CLI sends on stdin. Unknown fields are allowed: the CLI adds fields.

use std::path::PathBuf;

use loom_core::kit::{Brief, ENV_BRIEF};
use serde::Deserialize;

use super::HookEnv;

/// The fields of the hook input that the kit reads.
#[derive(Debug, Default, Deserialize)]
pub(super) struct HookInput {
    /// The directory the CLI ran the hook in.
    cwd: Option<PathBuf>,
    /// The tool of a `PreToolUse` call.
    pub(super) tool_name: Option<String>,
    /// The tool's input, whatever its shape.
    #[serde(default)]
    tool_input: serde_json::Value,
}

/// The input fields of the tools the hooks look into.
#[derive(Debug, Default, Deserialize)]
struct ToolInput {
    /// The `Skill` tool's skill name.
    skill: Option<String>,
    /// The `Agent`/`Task` tool's prompt.
    prompt: Option<String>,
}

impl HookInput {
    /// Parses `stdin`; the error is the text a hook shows as its reason.
    pub(super) fn parse(stdin: &str) -> Result<Self, String> {
        serde_json::from_str(stdin).map_err(|e| format!("malformed hook input: {e}"))
    }

    fn tool_input(&self) -> ToolInput {
        serde_json::from_value(self.tool_input.clone()).unwrap_or_default()
    }

    /// The `skill` of a `Skill` call.
    pub(super) fn skill(&self) -> Option<String> {
        self.tool_input().skill
    }

    /// The `prompt` of an `Agent`/`Task` call.
    pub(super) fn prompt(&self) -> Option<String> {
        self.tool_input().prompt
    }
}

/// The work tree: the input's `cwd`, else the process's.
pub(super) fn work_dir(input: &Result<HookInput, String>, env: &HookEnv) -> PathBuf {
    match input {
        Ok(HookInput { cwd: Some(cwd), .. }) => cwd.clone(),
        _ => env.work.clone(),
    }
}

/// Reads and parses the brief named by the environment; the error is a sentence for the reason.
pub(super) fn read_brief(env: &HookEnv) -> Result<Brief, String> {
    let path = env
        .brief
        .as_deref()
        .ok_or_else(|| format!("{ENV_BRIEF} is not set"))?;
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read the brief {}: {e}", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("bad brief {}: {e}", path.display()))
}
