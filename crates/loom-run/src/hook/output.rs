//! The JSON a hook prints, per Claude Code's hooks documentation.

use serde::Serialize;

use super::HookOutput;

/// The `hookSpecificOutput` object; the fields a hook does not use are left out.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Specific<'a> {
    hook_event_name: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    permission_decision: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    permission_decision_reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    additional_context: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Wrapper<'a> {
    hook_specific_output: Specific<'a>,
}

#[derive(Serialize)]
struct Block<'a> {
    decision: &'a str,
    reason: &'a str,
}

fn print(value: &impl Serialize) -> HookOutput {
    // Serializing these plain structs cannot fail; no decision is the safe fallback.
    HookOutput {
        stdout: serde_json::to_string(value).unwrap_or_default(),
    }
}

/// A `PreToolUse` denial.
pub(super) fn deny(reason: &str) -> HookOutput {
    print(&Wrapper {
        hook_specific_output: Specific {
            hook_event_name: "PreToolUse",
            permission_decision: Some("deny"),
            permission_decision_reason: Some(reason),
            additional_context: None,
        },
    })
}

/// A `Stop` block.
pub(super) fn block(reason: &str) -> HookOutput {
    print(&Block {
        decision: "block",
        reason,
    })
}

/// `SessionStart` context.
pub(super) fn context(text: &str) -> HookOutput {
    print(&Wrapper {
        hook_specific_output: Specific {
            hook_event_name: "SessionStart",
            permission_decision: None,
            permission_decision_reason: None,
            additional_context: Some(text),
        },
    })
}
