//! `PreToolUse`: denies the tools that wait for a human, the removed skills (R-c), and in the
//! implementer role a final reviewer (R-u); every subagent start of the implementer is logged.
//! The implementer's subagent starts are also denied until it has loaded the kit's skill
//! `subagent-driven-development`, which this hook records in the skills log (decision 0040).

use std::path::Path;

use loom_core::kit::{DECIDER_TOOL, LOOM_POINTER, REMOVED_SKILLS, Role, WORKER_DISALLOWED_TOOLS};

use super::input::{HookInput, read_brief};
use super::output::deny;
use super::{HookEnv, HookOutput};
use crate::dispatch::{self, Entry, Openings, Template};

/// The reason of a denied final review (spec R-u).
const FINAL_REVIEW_DENIED: &str =
    "the whole-branch review is Loom's review service (P07); finish with the PR";

pub(super) fn run(
    role: Role,
    env: &HookEnv,
    input: &Result<HookInput, String>,
    work: &Path,
) -> HookOutput {
    match decide(role, env, input, work) {
        Ok(None) => HookOutput::empty(),
        Ok(Some(reason)) | Err(reason) => deny(&reason),
    }
}

/// `Ok(Some(reason))` denies, `Ok(None)` has no decision, `Err(reason)` is a failure that denies.
fn decide(
    role: Role,
    env: &HookEnv,
    input: &Result<HookInput, String>,
    work: &Path,
) -> Result<Option<String>, String> {
    let input = input.as_ref().map_err(Clone::clone)?;
    let tool = input
        .tool_name
        .as_deref()
        .ok_or("malformed hook input: no tool_name")?;
    // A worker run without its brief is broken; let nothing through unexamined.
    if env.brief.is_none() {
        return Err(read_brief(env).err().unwrap_or_default());
    }
    if WORKER_DISALLOWED_TOOLS.contains(&tool) {
        return Ok(Some(format!(
            "{tool} waits for a human and nobody answers in this run; ask the decider with {DECIDER_TOOL} instead"
        )));
    }
    match tool {
        "Skill" => {
            let skill = input.skill()?;
            if is_removed(&skill) {
                return Ok(Some(LOOM_POINTER.to_owned()));
            }
            if role == Role::Implementer && dispatch::is_sdd(&skill) {
                let entry = dispatch::SkillEntry::now(role, dispatch::SDD_SKILL)
                    .map_err(|e| format!("skills log: {e}"))?;
                dispatch::record_skill(work, &entry).map_err(|e| format!("skills log: {e}"))?;
            }
            Ok(None)
        }
        "Agent" | "Task" if role == Role::Implementer => {
            let gated =
                !dispatch::sdd_loaded(work, role).map_err(|e| format!("skills log: {e}"))?;
            let final_review = dispatch_denied(env, input, work, gated)?;
            Ok(if gated {
                Some(SKILL_FIRST.to_owned())
            } else {
                final_review.then(|| FINAL_REVIEW_DENIED.to_owned())
            })
        }
        _ => Ok(None),
    }
}

/// The reason of a subagent start before the skill is loaded (decision 0040).
const SKILL_FIRST: &str = "load the skill loom-kit:subagent-driven-development first (the Skill tool), then build each subagent's prompt from its templates (decision 0040)";

/// Whether `skill` names a removed skill, however the model wrote it: with surrounding
/// whitespace, a leading `/` or a `plugin:` prefix.
fn is_removed(skill: &str) -> bool {
    let skill = skill.trim().trim_start_matches('/').trim();
    let name = skill.rsplit_once(':').map_or(skill, |(_, name)| name);
    REMOVED_SKILLS.contains(&name)
}

/// Classifies and logs a subagent start; `true` when it is a final review. The start is logged
/// as denied when it is a final review or `gated` (the skill is not loaded yet).
fn dispatch_denied(
    env: &HookEnv,
    input: &HookInput,
    work: &Path,
    gated: bool,
) -> Result<bool, String> {
    let root = env
        .plugin_root
        .as_deref()
        .ok_or("CLAUDE_PLUGIN_ROOT is not set, so subagent prompts cannot be classified")?;
    let openings = Openings::from_kit(root).map_err(|e| e.to_string())?;
    let template = dispatch::classify(&input.prompt()?, &openings);
    let final_review = template == Template::FinalReviewer;
    let entry = Entry::now(Role::Implementer, template, !(final_review || gated))
        .map_err(|e| format!("dispatch log: {e}"))?;
    dispatch::append(work, &entry).map_err(|e| format!("dispatch log: {e}"))?;
    Ok(final_review)
}
