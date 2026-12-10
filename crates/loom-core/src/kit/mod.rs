//! The workflow kit's contract: the roles a worker can have, the brief Loom hands it, and the
//! shape of the `ask_decider` tool. Loom and the kit agree on these types and nothing else.

mod brief;
mod decider;
mod role;

pub use brief::{Brief, BriefCriterion, BriefError, BriefStory};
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
/// The `BMad` skills the kit removes (spec R-c); the pre-tool-use hook denies them in worker mode.
pub const REMOVED_SKILLS: [&str; 6] = [
    "bmad-agent-dev",
    "bmad-build",
    "bmad-build-auto",
    "bmad-code-review",
    "bmad-qa-generate-e2e-tests",
    "bmad-walkthrough",
];
/// What the kit says to any request to build, implement, test or review code (spec R-c).
pub const LOOM_POINTER: &str = "In this kit, building runs in Loom: mark the epic or story `loom: ready` in the planning repo.";
/// The version of the brief's format.
pub const BRIEF_FORMAT: u32 = 2;
/// Where the planning repo's files are in the container.
pub const PLAN_ROOT: &str = "/plan";
/// The heading of the refiner's section that lists the decisions made during refinement.
pub const DECISIONS_HEADING: &str = "## Decisions during refinement";
/// The heading of the design's section that names what already exists and is used (decision 0048).
pub const WHAT_EXISTS_HEADING: &str = "## What exists";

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

    // AC: TU-04.4
    #[test]
    fn worker_disallowed_tools_are_the_three() {
        assert_eq!(
            WORKER_DISALLOWED_TOOLS,
            ["AskUserQuestion", "EnterPlanMode", "ExitPlanMode"]
        );
    }

    // AC: TU-04.3
    #[test]
    fn removed_skills_and_pointer_are_the_r_c_values() {
        assert_eq!(REMOVED_SKILLS.len(), 6);
        assert!(
            REMOVED_SKILLS.contains(&"bmad-build") && REMOVED_SKILLS.contains(&"bmad-walkthrough")
        );
        assert!(LOOM_POINTER.starts_with("In this kit, building runs in Loom:"));
        assert!(LOOM_POINTER.ends_with("`loom: ready` in the planning repo."));
    }

    #[test]
    fn the_brief_schema_has_the_format_2_fields() {
        let (_, schema) = schemas().into_iter().find(|(n, _)| *n == "brief").unwrap();
        let text = serde_json::to_string(&schema).unwrap();
        for field in ["run_id", "story_runs", "plan_root"] {
            assert!(text.contains(field), "{field}");
        }
        assert_eq!(DECISIONS_HEADING, "## Decisions during refinement");
        assert_eq!(WHAT_EXISTS_HEADING, "## What exists");
    }

    #[test]
    fn schemas_are_named_and_complete() {
        let names: Vec<_> = schemas().into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["brief", "ask-decider", "decider-reply"]);
    }
}
