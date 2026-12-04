//! Behaviour tests of the worker's brief.

use std::path::Path;

use loom_core::kit::{BRIEF_FORMAT, DECIDER_TOOL, Role};
use loom_core::run::RunId;
use loom_plan::brief::{BriefError, for_slicer, for_story};
use loom_plan::{PlanningRepo, Sections, criteria, read};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn valid() -> Result<PlanningRepo, Box<dyn std::error::Error>> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/valid");
    Ok(read(&root)?)
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// A copy of `valid/` whose `app` component.toml has `extra` appended.
fn with_component_settings(
    extra: &str,
) -> Result<(tempfile::TempDir, PlanningRepo), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/valid");
    copy_dir(&src, dir.path())?;
    let toml = dir.path().join("components/app/component.toml");
    let mut text = std::fs::read_to_string(&toml)?;
    text.push_str(extra);
    std::fs::write(&toml, text)?;
    let repo = read(dir.path())?;
    Ok((dir, repo))
}

// AC: TU-04.6
#[test]
fn refiner_brief_carries_criteria_and_default_paths() -> TestResult {
    let repo = valid()?;
    let (earlier, run) = (RunId::new(), RunId::new());
    let brief = for_story(&repo, "APP-2", Role::Refiner, run, vec![earlier, run])?;
    assert_eq!(brief.format, BRIEF_FORMAT);
    assert_eq!(brief.run_id, run);
    assert_eq!(brief.story_runs, vec![earlier, run]);
    assert_eq!(brief.plan_root, "/plan");
    assert_eq!(brief.role, Role::Refiner);
    assert_eq!(brief.decider_tool, DECIDER_TOOL);
    let story = brief.story.ok_or("no story")?;
    assert_eq!(story.key, "APP-2");
    assert_eq!(story.title, "Add an item to the cart");
    assert!(story.file.ends_with("epic-cart/tickets/story-add-item.md"));
    assert!(story.file.starts_with("components/app/"));
    assert_eq!(story.criteria.len(), 2);
    assert_eq!(story.criteria[0].id, "APP-2.1");
    assert_eq!(story.criteria[1].id, "APP-2.2");
    let text = std::fs::read_to_string(repo.root.join(&story.file))?;
    let parsed = criteria(&Sections::from_file_text(&text), "Requirements");
    assert_eq!(parsed.len(), 2);
    assert_eq!(story.criteria[0].text, parsed[0].text);
    assert_eq!(story.criteria[1].text, parsed[1].text);
    assert_eq!(
        brief.design_path.as_deref(),
        Some("docs/specs/stories/APP-2-add-item.md")
    );
    assert_eq!(
        brief.plan_path.as_deref(),
        Some("docs/plans/APP-2-add-item.md")
    );
    assert!(brief.output_dir.is_none() && brief.epic.is_none());
    Ok(())
}

// AC: TU-04.6
#[test]
fn component_patterns_decide_the_paths() -> TestResult {
    let (_dir, repo) = with_component_settings(
        "spec_path = \"design/{key}/{slug}.md\"\nplan_path = \"plans/{story}.md\"\n",
    )?;
    let brief = for_story(&repo, "APP-2", Role::Implementer, RunId::new(), vec![])?;
    assert_eq!(brief.role, Role::Implementer);
    assert_eq!(
        brief.design_path.as_deref(),
        Some("design/APP-2/add-item.md")
    );
    assert_eq!(brief.plan_path.as_deref(), Some("plans/APP-2-add-item.md"));
    Ok(())
}

// AC: TU-04.6
#[test]
fn a_bad_pattern_is_an_error() -> TestResult {
    let (_dir, repo) = with_component_settings("spec_path = \"docs/{nope}.md\"\n")?;
    let err = for_story(&repo, "APP-2", Role::Refiner, RunId::new(), vec![]).err();
    assert!(matches!(err, Some(BriefError::Path(_))), "{err:?}");
    Ok(())
}

// AC: TU-04.6
#[test]
fn unknown_key_is_an_error() -> TestResult {
    let repo = valid()?;
    let err = for_story(&repo, "APP-999", Role::Refiner, RunId::new(), vec![]).err();
    assert!(matches!(err, Some(BriefError::UnknownStory(_))), "{err:?}");
    Ok(())
}

// AC: TU-04.6
#[test]
fn a_slicer_role_needs_the_slicer_function() -> TestResult {
    let repo = valid()?;
    let err = for_story(&repo, "APP-2", Role::Slicer, RunId::new(), vec![]).err();
    assert!(matches!(err, Some(BriefError::SlicerRole)), "{err:?}");
    Ok(())
}

// AC: TU-04.6
#[test]
fn a_story_without_a_file_has_no_criteria() -> TestResult {
    let dir = tempfile::tempdir()?;
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/valid");
    copy_dir(&src, dir.path())?;
    let file = dir
        .path()
        .join("components/app/initiative-checkout/tickets/epic-cart/tickets/story-add-item.md");
    std::fs::remove_file(file)?;
    let repo = read(dir.path())?;
    let err = for_story(&repo, "APP-2", Role::Refiner, RunId::new(), vec![]).err();
    assert!(matches!(err, Some(BriefError::NoCriteria(_))), "{err:?}");
    Ok(())
}

// AC: TU-04.6
#[test]
fn slicer_brief_names_the_epic_folder_and_output() -> TestResult {
    let repo = valid()?;
    let brief = for_slicer(&repo, "APP-1", "/work/out", RunId::new())?;
    assert_eq!(brief.role, Role::Slicer);
    assert_eq!(brief.output_dir.as_deref(), Some("/work/out"));
    assert_eq!(
        brief.epic.as_deref(),
        Some("components/app/initiative-checkout/tickets/epic-cart")
    );
    assert!(brief.story.is_none());
    assert_eq!(brief.decider_tool, DECIDER_TOOL);
    assert!(matches!(
        for_slicer(&repo, "APP-999", "/o", RunId::new()).err(),
        Some(BriefError::UnknownEpic(_))
    ));
    Ok(())
}
