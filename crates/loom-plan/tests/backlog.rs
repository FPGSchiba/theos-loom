//! Stories without an epic: the repo lists a component's `backlog/`, the brief builds for them
//! (P05 D4, decision 0045).

use std::path::Path;

use loom_core::kit::Role;
use loom_core::run::RunId;
use loom_plan::brief::for_story;
use loom_plan::{PlanningRepo, read};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn valid() -> Result<PlanningRepo, Box<dyn std::error::Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/valid");
    Ok(read(&root)?)
}

#[test]
fn the_planning_repo_lists_backlog_stories_without_an_epic() -> TestResult {
    let repo = valid()?;
    let app = repo
        .components
        .iter()
        .find(|c| c.id == "app")
        .ok_or("no component app")?;
    let keys: Vec<String> = app
        .backlog
        .iter()
        .filter_map(|s| s.key().map(ToString::to_string))
        .collect();
    assert_eq!(keys, ["APP-7"]);
    Ok(())
}

#[test]
fn a_backlog_story_gets_a_brief_with_criteria_and_no_epic() -> TestResult {
    let repo = valid()?;
    let run = RunId::new();
    let brief = for_story(&repo, "APP-7", Role::Implementer, run, vec![run])?;
    let story = brief.story.ok_or("no story")?;
    assert_eq!(story.key, "APP-7");
    assert_eq!(story.file, "components/app/backlog/bug-total-rounding.md");
    assert_eq!(story.criteria.len(), 1);
    assert_eq!(story.criteria[0].id, "APP-7.1");
    assert!(brief.epic.is_none());
    assert_eq!(
        brief.design_path.as_deref(),
        Some("docs/specs/stories/APP-7-total-rounding.md")
    );
    Ok(())
}
