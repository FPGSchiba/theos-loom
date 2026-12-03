//! The run brief Loom writes for a worker.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::Role;

/// What a worker is told about its run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    /// The brief's format version ([`super::BRIEF_FORMAT`]).
    pub format: u32,
    /// The worker's role.
    pub role: Role,
    /// The story, for a refiner or implementer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub story: Option<BriefStory>,
    /// The design document, repo-relative, for a refiner or implementer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub design_path: Option<String>,
    /// The plan, repo-relative.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan_path: Option<String>,
    /// For a slicer: the absolute path in the container where stories go.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_dir: Option<String>,
    /// For a slicer: the repo-relative epic folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epic: Option<String>,
    /// The tool to ask the decider with ([`super::DECIDER_TOOL`]).
    pub decider_tool: String,
}

/// The story a worker works on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BriefStory {
    /// The story key.
    pub key: String,
    /// The story title.
    pub title: String,
    /// The story file, repo-relative.
    pub file: String,
    /// The acceptance criteria.
    pub criteria: Vec<BriefCriterion>,
}

/// One acceptance criterion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BriefCriterion {
    /// The criterion id, such as `ED-12.3`.
    pub id: String,
    /// The criterion text.
    pub text: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit::{BRIEF_FORMAT, DECIDER_TOOL};

    #[test]
    fn brief_refuses_unknown_fields() {
        let json = r#"{"format":1,"role":"slicer","decider_tool":"t","extra":1}"#;
        assert!(serde_json::from_str::<Brief>(json).is_err());
    }

    #[test]
    fn brief_round_trips_a_refiner_brief() {
        let brief = Brief {
            format: BRIEF_FORMAT,
            role: Role::Refiner,
            story: Some(BriefStory {
                key: "ED-12".into(),
                title: "A story".into(),
                file: "stories/ED-12.md".into(),
                criteria: vec![BriefCriterion {
                    id: "ED-12.3".into(),
                    text: "It works".into(),
                }],
            }),
            design_path: Some("docs/design.md".into()),
            plan_path: Some("docs/plan.md".into()),
            output_dir: None,
            epic: None,
            decider_tool: DECIDER_TOOL.into(),
        };
        let json = serde_json::to_string(&brief).unwrap();
        assert!(!json.contains("output_dir"));
        assert_eq!(serde_json::from_str::<Brief>(&json).unwrap(), brief);
    }

    #[test]
    fn slicer_brief_needs_no_refiner_fields() {
        let json =
            r#"{"format":1,"role":"slicer","output_dir":"/o","epic":"e","decider_tool":"t"}"#;
        assert!(serde_json::from_str::<Brief>(json).is_ok());
    }
}
