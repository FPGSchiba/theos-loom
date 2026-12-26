//! The run brief Loom writes for a worker.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use thiserror::Error;

use super::{BRIEF_FORMAT, Role};
use crate::run::RunId;

/// What a worker is told about its run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    /// The brief's format version ([`super::BRIEF_FORMAT`]).
    pub format: u32,
    /// The worker's role.
    pub role: Role,
    /// This run.
    pub run_id: RunId,
    /// Every run of the story since its last restart from `queued`, this one included.
    pub story_runs: Vec<RunId>,
    /// Where the planning repo's files are in the container ([`super::PLAN_ROOT`]); the story's
    /// file is relative to it.
    pub plan_root: String,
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

/// Why a brief cannot be read.
#[derive(Debug, Error)]
pub enum BriefError {
    /// The brief is of another format than this build reads.
    #[error("the brief has format {found}, this build reads format {expected}")]
    Format {
        /// The format the brief says it has.
        found: u64,
        /// The format this build reads ([`BRIEF_FORMAT`]).
        expected: u32,
    },
    /// The text is not a brief.
    #[error("not a brief: {0}")]
    Invalid(#[from] serde_json::Error),
}

impl Brief {
    /// Reads a brief from JSON; a brief of another format is refused with its format named.
    ///
    /// # Errors
    /// [`BriefError::Format`] for another format, [`BriefError::Invalid`] for anything else.
    pub fn parse(text: &str) -> Result<Self, BriefError> {
        #[derive(Deserialize)]
        struct Header {
            format: u64,
        }
        let header: Header = serde_json::from_str(text)?;
        if header.format != u64::from(BRIEF_FORMAT) {
            return Err(BriefError::Format {
                found: header.format,
                expected: BRIEF_FORMAT,
            });
        }
        Ok(serde_json::from_str(text)?)
    }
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
    use crate::kit::{BRIEF_FORMAT, DECIDER_TOOL, PLAN_ROOT};

    fn sample() -> Brief {
        Brief {
            format: BRIEF_FORMAT,
            role: Role::Refiner,
            run_id: RunId::new(),
            story_runs: vec![RunId::new()],
            plan_root: PLAN_ROOT.into(),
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
        }
    }

    #[test]
    fn brief_refuses_unknown_fields() {
        let mut value = serde_json::to_value(sample()).unwrap();
        value["extra"] = 1.into();
        assert!(Brief::parse(&value.to_string()).is_err());
    }

    #[test]
    fn brief_round_trips_with_run_id_story_runs_and_plan_root() {
        let brief = sample();
        let json = serde_json::to_string(&brief).unwrap();
        assert!(!json.contains("output_dir"));
        assert!(
            json.contains("run_id") && json.contains("story_runs") && json.contains("plan_root")
        );
        assert_eq!(Brief::parse(&json).unwrap(), brief);
        assert_eq!(BRIEF_FORMAT, 2);
        assert_eq!(PLAN_ROOT, "/plan");
    }

    #[test]
    fn a_format_1_brief_is_refused_naming_both_formats() {
        let json =
            r#"{"format":1,"role":"slicer","output_dir":"/o","epic":"e","decider_tool":"t"}"#;
        let err = Brief::parse(json).unwrap_err();
        assert!(
            matches!(
                err,
                BriefError::Format {
                    found: 1,
                    expected: 2
                }
            ),
            "{err}"
        );
        let text = err.to_string();
        assert!(
            text.contains('1') && text.contains('2') && text.contains("format"),
            "{text}"
        );
    }

    #[test]
    fn a_brief_without_a_format_or_with_bad_json_is_invalid() {
        for json in ["{", r#"{"role":"slicer"}"#] {
            assert!(
                matches!(Brief::parse(json), Err(BriefError::Invalid(_))),
                "{json}"
            );
        }
    }
}
