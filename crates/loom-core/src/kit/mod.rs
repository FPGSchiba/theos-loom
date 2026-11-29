//! The workflow kit's contract: the roles a worker can have, the brief Loom hands it, and the
//! shape of the `ask_decider` tool. Loom and the kit agree on these types and nothing else.

mod brief;
mod decider;
mod role;

pub use brief::{Brief, BriefCriterion, BriefStory};
pub use decider::{AskDecider, AskKind, AskOption, DecidedBy, DeciderReply, Outcome};
pub use role::{ParseRoleError, Role};

/// Environment variable that carries the worker's role.
pub const ENV_ROLE: &str = "LOOM_ROLE";
/// Environment variable that carries the path of the run brief.
pub const ENV_BRIEF: &str = "LOOM_BRIEF";
/// The MCP tool a worker calls to ask the decider.
pub const DECIDER_TOOL: &str = "mcp__loom__ask_decider";
/// Tools that wait for a human; Loom removes and blocks them for every worker.
pub const WORKER_DISALLOWED_TOOLS: [&str; 3] = ["AskUserQuestion", "EnterPlanMode", "ExitPlanMode"];
/// The version of the brief's format.
pub const BRIEF_FORMAT: u32 = 1;

/// The JSON Schemas of the contract, by name: `brief`, `ask-decider`, `decider-reply`.
#[must_use]
pub fn schemas() -> Vec<(&'static str, schemars::Schema)> {
    vec![
        ("brief", schemars::schema_for!(Brief)),
        ("ask-decider", schemars::schema_for!(AskDecider)),
        ("decider-reply", schemars::schema_for!(DeciderReply)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    // AC: TU-04.4
    fn worker_disallowed_tools_are_the_three() {
        assert_eq!(
            WORKER_DISALLOWED_TOOLS,
            ["AskUserQuestion", "EnterPlanMode", "ExitPlanMode"]
        );
    }

    #[test]
    fn schemas_are_named_and_complete() {
        let names: Vec<_> = schemas().into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["brief", "ask-decider", "decider-reply"]);
    }
}
