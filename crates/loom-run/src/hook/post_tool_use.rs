//! `PostToolUse`: appends the final answer of a builder-check subagent to the dispatch log
//! (spec R-k), where the socket server reads it when an approval comes.
//!
//! The hook never blocks: a tool that already ran cannot be denied, so it always prints nothing
//! and logs what went wrong. Without a role, for other tools and for other templates it does
//! nothing.

use std::path::Path;

use loom_core::kit::Role;

use super::input::HookInput;
use super::{HookEnv, HookOutput};
use crate::dispatch::answers::{self, AnswerEntry};
use crate::dispatch::{self, Openings, Template};

pub(super) fn run(
    role: Role,
    env: &HookEnv,
    input: &Result<HookInput, String>,
    work: &Path,
) -> HookOutput {
    if let Err(reason) = record(role, env, input, work) {
        tracing::warn!("post-tool-use hook: {reason}");
    }
    HookOutput::empty()
}

fn record(
    role: Role,
    env: &HookEnv,
    input: &Result<HookInput, String>,
    work: &Path,
) -> Result<(), String> {
    let input = input.as_ref().map_err(Clone::clone)?;
    if !matches!(input.tool_name.as_deref(), Some("Agent" | "Task")) {
        return Ok(());
    }
    let root = env
        .plugin_root
        .as_deref()
        .ok_or("CLAUDE_PLUGIN_ROOT is not set, so subagent prompts cannot be classified")?;
    let openings = Openings::from_kit(root).map_err(|e| e.to_string())?;
    if dispatch::classify(&input.prompt()?, &openings) != Template::BuilderCheck {
        return Ok(());
    }
    let entry = AnswerEntry::now(role, Template::BuilderCheck, input.response_text())
        .map_err(|e| format!("dispatch log: {e}"))?;
    answers::record(work, &entry).map_err(|e| format!("dispatch log: {e}"))
}
