//! Compliance stories: keys, rendering and the plan check.

use std::fs;
use std::path::Path;

use loom_core::component::StoryKind;
use loom_gate::compliance::{
    drop_story, is_story_path, kind_of, render_story, story_key, story_key_after, story_path,
};
use loom_gate::report::{Report, RuleId, RuleResult};
use loom_plan::model::Origin;
use loom_plan::{check, read};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const LOOM_TOML: &str = "format = 1\n\n[project]\nid = \"shop\"\nname = \"Shop\"\n";
const COMPONENT_TOML: &str = "format = 1

[component]
id = \"web\"
name = \"Web\"
repo = \"git@example.com:shop/web.git\"
default_branch = \"main\"
";

fn leaf(key: &str) -> String {
    format!(
        "---\ntype: story\ntitle: \"S {key}\"\nkey: {key}\nloom: ready\n---\n\n# S\n\n## Requirements\n\n1. **A**\n   **Given** a\n   **When** b\n   **Then** c\n"
    )
}

fn write(root: &Path, path: &str, text: &str) -> TestResult {
    let target = root.join(path);
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(target, text)?;
    Ok(())
}

/// A planning repo with component `web` whose backlog has stories with `keys`.
fn planning(keys: &[&str]) -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let tmp = tempfile::tempdir()?;
    write(tmp.path(), "loom.toml", LOOM_TOML)?;
    write(tmp.path(), "components/web/component.toml", COMPONENT_TOML)?;
    for (n, key) in keys.iter().enumerate() {
        write(
            tmp.path(),
            &format!("components/web/backlog/story-{n}.md"),
            &leaf(key),
        )?;
    }
    Ok(tmp)
}

fn report() -> Report {
    Report::new(vec![
        RuleResult::fail(RuleId::R1, vec!["README.md is missing".into()]),
        RuleResult::fail(RuleId::R3, vec!["branch protection is off".into()]),
        RuleResult::fail(RuleId::R7, vec!["a .env file is tracked".into()]),
        RuleResult::pass(RuleId::R2),
    ])
}

// AC: TU-06.4
#[test]
fn story_key_uses_most_common_prefix() -> TestResult {
    let tmp = planning(&["CE-1", "CE-4", "XX-9"])?;
    let repo = read(tmp.path())?;
    assert_eq!(story_key(&repo, "web"), "CE-5");
    Ok(())
}

// AC: TU-06.4
#[test]
fn story_key_after_skips_keys_taken_outside_the_plan() -> TestResult {
    let tmp = planning(&["CE-1", "CE-4"])?;
    let repo = read(tmp.path())?;
    let taken = ["CE-7".to_owned(), "XX-20".to_owned(), "CE-x".to_owned()];
    assert_eq!(story_key_after(&repo, "web", &taken), "CE-8");
    assert_eq!(story_key_after(&repo, "web", &[]), story_key(&repo, "web"));
    Ok(())
}

// AC: TU-06.4
#[test]
fn only_r3_is_a_settings_rule() {
    assert_eq!(kind_of(RuleId::R3), StoryKind::Settings);
    for rule in [RuleId::R1, RuleId::R2, RuleId::R10, RuleId::R12] {
        assert_eq!(kind_of(rule), StoryKind::Files);
    }
}

// AC: TU-06.4
#[test]
fn story_key_falls_back_to_component_id() -> TestResult {
    let tmp = planning(&[])?;
    let repo = read(tmp.path())?;
    assert_eq!(story_key(&repo, "web"), "WEB-1");
    assert_eq!(story_key(&repo, "my-editor_2"), "MYEDITOR2-1");
    Ok(())
}

// AC: TU-06.4
#[test]
fn render_story_passes_plan_check() -> TestResult {
    for (kind, n) in [(StoryKind::Files, 1), (StoryKind::Settings, 1)] {
        let tmp = planning(&["WEB-1"])?;
        let repo = read(tmp.path())?;
        let key = story_key(&repo, "web");
        let text = render_story(kind, &key, &report(), "web");
        write(tmp.path(), &story_path("web", kind, n), &text)?;
        let repo = read(tmp.path())?;
        let findings = check(&repo);
        assert!(findings.is_empty(), "{kind:?}: {findings:#?}\n{text}");
        let story = repo.components[0]
            .backlog
            .iter()
            .find(|s| s.key().is_some_and(|k| k.to_string() == key))
            .ok_or("the story was not read")?;
        let file = story.file.as_ref().ok_or("no file")?;
        assert_eq!(file.front.origin, Some(Origin::Compliance));
    }
    Ok(())
}

// AC: TU-06.4
#[test]
fn files_story_is_ready_and_settings_story_is_not() {
    let files = render_story(StoryKind::Files, "WEB-2", &report(), "web");
    let settings = render_story(StoryKind::Settings, "WEB-3", &report(), "web");
    assert!(files.contains("loom: ready"), "{files}");
    assert!(!settings.contains("loom:"), "{settings}");
    assert!(files.contains("README and agent instructions"), "{files}");
    assert!(files.contains("Forbidden paths"), "{files}");
    assert!(!files.contains("Required checks"), "{files}");
    assert!(settings.contains("Required checks"), "{settings}");
    assert!(!settings.contains("Forbidden paths"), "{settings}");
}

// AC: TU-06.4
#[test]
fn story_path_and_shape() {
    assert_eq!(
        story_path("web", StoryKind::Files, 2),
        "components/web/backlog/story-compliance-files-2.md"
    );
    assert!(is_story_path(
        "components/web/backlog/story-compliance-settings-10.md"
    ));
    for bad in [
        "README.md",
        "_state/web/component.toml",
        "components/../backlog/story-compliance-files-1.md",
        "components/a/b/backlog/story-compliance-files-1.md",
        "components/web/backlog/story-compliance-other-1.md",
        "components/web/backlog/story-compliance-files-x.md",
    ] {
        assert!(!is_story_path(bad), "{bad}");
    }
}

// AC: TU-06.4
#[test]
fn drop_story_sets_status_and_keeps_the_rest() -> TestResult {
    let text = render_story(StoryKind::Files, "WEB-2", &report(), "web");
    let dropped = drop_story(&text);
    assert!(dropped.contains("\nstatus: dropped\n"), "{dropped}");
    assert_eq!(dropped.replace("status: dropped\n", ""), text);
    assert_eq!(drop_story(&dropped), dropped);
    let tmp = planning(&[])?;
    write(
        tmp.path(),
        &story_path("web", StoryKind::Files, 1),
        &dropped,
    )?;
    let repo = read(tmp.path())?;
    assert!(repo.components[0].backlog[0].is_dropped());
    Ok(())
}
