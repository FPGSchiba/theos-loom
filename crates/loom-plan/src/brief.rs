//! A worker's brief, built from the planning repo (spec §4.2 R-f, R-g).

use loom_core::kit::{
    BRIEF_FORMAT, Brief, BriefCriterion, BriefStory, DECIDER_TOOL, PLAN_ROOT, Role,
};
use loom_core::run::RunId;
use thiserror::Error;

use crate::index::{Index, StoryAt};
use crate::paths::{DEFAULT_PLAN_PATH, DEFAULT_SPEC_PATH, PathPatternError, expand, slug_of};
use crate::repo::PlanningRepo;

/// Why a brief cannot be built.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum BriefError {
    /// No story, spike or bug has this key.
    #[error("no story has the key `{0}`")]
    UnknownStory(String),
    /// No epic with a file has this key.
    #[error("no epic has the key `{0}`")]
    UnknownEpic(String),
    /// The story has no file or no numbered criteria.
    #[error("the story `{0}` has no file with numbered criteria")]
    NoCriteria(String),
    /// A slicer brief was asked of `for_story`.
    #[error("a slicer works on an epic: use `for_slicer`")]
    SlicerRole,
    /// The component's `spec_path` or `plan_path` cannot be expanded.
    #[error("the design or plan path pattern is bad: {0}")]
    Path(#[from] PathPatternError),
}

/// The brief of a refiner or implementer for the story `key`, for the run `run_id`;
/// `story_runs` are all the runs of the story since its last restart from `queued`.
///
/// # Errors
/// An unknown key, a story without criteria, the slicer role, or a bad path pattern.
pub fn for_story(
    repo: &PlanningRepo,
    key: &str,
    role: Role,
    run_id: RunId,
    story_runs: Vec<RunId>,
) -> Result<Brief, BriefError> {
    if role == Role::Slicer {
        return Err(BriefError::SlicerRole);
    }
    let index = Index::build(repo);
    let at = index
        .stories
        .iter()
        .find(|at| at.story.key().is_some_and(|k| k.to_string() == key))
        .ok_or_else(|| BriefError::UnknownStory(key.to_owned()))?;
    let file = at
        .story
        .file
        .as_ref()
        .filter(|_| !at.story.criteria().is_empty())
        .ok_or_else(|| BriefError::NoCriteria(key.to_owned()))?;
    let criteria = at
        .story
        .criterion_ids()
        .into_iter()
        .zip(at.story.criteria())
        .map(|(id, c)| BriefCriterion {
            id: id.to_string(),
            text: c.text.clone(),
        })
        .collect();
    let (design_path, plan_path) = paths(at, key, &file.stem)?;
    Ok(Brief {
        format: BRIEF_FORMAT,
        role,
        run_id,
        story_runs,
        plan_root: PLAN_ROOT.to_owned(),
        story: Some(BriefStory {
            key: key.to_owned(),
            title: at.story.title().to_owned(),
            file: file.path.clone(),
            criteria,
        }),
        design_path: Some(design_path),
        plan_path: Some(plan_path),
        output_dir: None,
        epic: None,
        decider_tool: DECIDER_TOOL.to_owned(),
    })
}

/// The design and plan paths of a story: its component's patterns, else the defaults.
fn paths(at: &StoryAt<'_>, key: &str, stem: &str) -> Result<(String, String), PathPatternError> {
    let settings = at.component.settings.as_ref().map(|s| &s.component);
    let spec = settings
        .and_then(|s| s.spec_path.as_deref())
        .unwrap_or(DEFAULT_SPEC_PATH);
    let plan = settings
        .and_then(|s| s.plan_path.as_deref())
        .unwrap_or(DEFAULT_PLAN_PATH);
    let slug = slug_of(stem);
    Ok((expand(spec, key, slug)?, expand(plan, key, slug)?))
}

/// The brief of a slicer for the epic `epic_key`, whose stories go to `output_dir`, for the run
/// `run_id`.
///
/// # Errors
/// An unknown epic key.
pub fn for_slicer(
    repo: &PlanningRepo,
    epic_key: &str,
    output_dir: &str,
    run_id: RunId,
) -> Result<Brief, BriefError> {
    let index = Index::build(repo);
    let at = index
        .epics
        .iter()
        .find(|at| at.epic.key().is_some_and(|k| k.to_string() == epic_key))
        .ok_or_else(|| BriefError::UnknownEpic(epic_key.to_owned()))?;
    Ok(Brief {
        format: BRIEF_FORMAT,
        role: Role::Slicer,
        run_id,
        story_runs: Vec::new(),
        plan_root: PLAN_ROOT.to_owned(),
        story: None,
        design_path: None,
        plan_path: None,
        output_dir: Some(output_dir.to_owned()),
        epic: Some(at.epic.path.clone()),
        decider_tool: DECIDER_TOOL.to_owned(),
    })
}
