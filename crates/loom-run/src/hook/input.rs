//! The hook JSON the CLI sends on stdin. Unknown fields are allowed: the CLI adds fields.

use std::path::PathBuf;

use loom_core::kit::{Brief, ENV_BRIEF};

use crate::dispatch::top_level;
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
    /// Whether an earlier Stop hook already kept the agent going.
    #[serde(default)]
    stop_hook_active: bool,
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

    fn tool_input(&self) -> Result<ToolInput, String> {
        serde_json::from_value(self.tool_input.clone())
            .map_err(|e| format!("malformed hook input: tool_input: {e}"))
    }

    /// The `skill` of a `Skill` call, as the model wrote it.
    pub(super) fn skill(&self) -> Result<String, String> {
        self.tool_input()?
            .skill
            .ok_or_else(|| "malformed hook input: the Skill call has no `skill`".to_owned())
    }

    /// The `prompt` of an `Agent`/`Task` call.
    pub(super) fn prompt(&self) -> Result<String, String> {
        self.tool_input()?
            .prompt
            .ok_or_else(|| "malformed hook input: the subagent call has no `prompt`".to_owned())
    }

    /// Whether an earlier Stop hook already kept the agent going.
    pub(super) fn stop_hook_active(&self) -> bool {
        self.stop_hook_active
    }
}

/// The work tree: the top level of the clone that holds the input's `cwd` (else the process's
/// directory). The `cwd` may be a subdirectory, and the brief's paths are relative to the top
/// level. When git cannot name it, the directory itself is returned and the failure surfaces
/// where it is used.
pub(super) fn work_dir(input: &Result<HookInput, String>, env: &HookEnv) -> PathBuf {
    let dir = match input {
        Ok(HookInput { cwd: Some(cwd), .. }) => cwd.clone(),
        _ => env.work.clone(),
    };
    top_level(&dir).unwrap_or(dir)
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
