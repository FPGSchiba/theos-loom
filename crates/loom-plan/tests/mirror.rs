//! Behaviour tests of `mirror::render`: the `_state/` files of a planning repo.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use loom_core::state::{
    EpicStatus, EpicWork, ItemKind, ItemRef, ItemSnapshot, ItemStatus, StoryStatus,
};
use loom_plan::mirror::render;
use loom_plan::model::StateMirror;
use loom_plan::{PlanningRepo, Rule, Severity, check, read};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mirror")
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn item(kind: ItemKind, key: &str, epic: Option<&str>) -> ItemRef {
    ItemRef {
        project: "shop".to_owned(),
        kind,
        key: key.to_owned(),
        component: "web".to_owned(),
        epic: epic.map(str::to_owned),
    }
}

fn epic(key: &str, status: EpicStatus) -> ItemSnapshot {
    ItemSnapshot {
        item: item(ItemKind::Epic, key, None),
        status: ItemStatus::Epic(status),
    }
}

fn story(key: &str, epic: Option<&str>, status: StoryStatus) -> ItemSnapshot {
    ItemSnapshot {
        item: item(ItemKind::Story, key, epic),
        status: ItemStatus::Story(status),
    }
}

fn snapshot() -> Vec<ItemSnapshot> {
    vec![
        epic(
            "SH-1",
            EpicStatus::Blocked {
                from: EpicWork::Active,
            },
        ),
        story("SH-2", Some("SH-1"), StoryStatus::Implementing),
        story("SH-3", Some("SH-1"), StoryStatus::Queued),
        story("SH-5", None, StoryStatus::Queued),
    ]
}

fn repo() -> Result<PlanningRepo, Box<dyn std::error::Error>> {
    Ok(read(&fixture())?)
}

fn parsed(files: &BTreeMap<String, String>, path: &str) -> Result<StateMirror, String> {
    let text = files.get(path).ok_or(format!("no file {path}"))?;
    StateMirror::parse(path, text).map_err(|f| f.message)
}

// AC: TU-02.3
#[test]
fn renders_one_file_per_epic_and_a_backlog() -> TestResult {
    let files = render(&snapshot(), &repo()?);
    assert_eq!(
        files.keys().map(String::as_str).collect::<Vec<_>>(),
        ["_state/web/SH-1.toml", "_state/web/backlog.toml"]
    );
    assert_eq!(
        files["_state/web/SH-1.toml"],
        "format = 1\nepic = \"blocked\"\n\n[stories]\nSH-2 = \"implementing\"\nSH-3 = \"queued\"\n"
    );
    assert_eq!(
        files["_state/web/backlog.toml"],
        "format = 1\n\n[stories]\nSH-5 = \"queued\"\n"
    );
    Ok(())
}

// AC: TU-02.3
#[test]
fn round_trips_through_parse() -> TestResult {
    let files = render(&snapshot(), &repo()?);
    for (path, text) in &files {
        let mirror = StateMirror::parse(path, text).map_err(|f| f.message)?;
        assert_eq!(toml::to_string(&mirror)?, *text);
    }
    let epic = parsed(&files, "_state/web/SH-1.toml")?;
    assert_eq!(epic.epic, Some(loom_core::state::EpicState::Blocked));
    assert_eq!(epic.stories.len(), 2);
    assert_eq!(parsed(&files, "_state/web/backlog.toml")?.epic, None);
    Ok(())
}

// AC: TU-02.3
#[test]
fn deterministic() -> TestResult {
    let repo = repo()?;
    let items = snapshot();
    let first = render(&items, &repo);
    assert_eq!(render(&items, &repo), first);
    let mut shuffled = items;
    shuffled.reverse();
    shuffled.swap(0, 2);
    assert_eq!(render(&shuffled, &repo), first);
    Ok(())
}

// AC: TU-02.3
#[test]
fn leaves_out_items_gone_from_the_repo() -> TestResult {
    let mut items = snapshot();
    items.push(epic("SH-99", EpicStatus::Active));
    items.push(story("SH-98", Some("SH-1"), StoryStatus::Queued));
    items.push(story("SH-97", None, StoryStatus::Queued));
    // SH-3 is under SH-1 in the repo, not under SH-9.
    items.push(story("SH-3", Some("SH-9"), StoryStatus::Queued));
    // The epic rule alone: right key, wrong epic.
    items.push(story("SH-5", Some("SH-1"), StoryStatus::Merged));
    items.push(story("SH-2", None, StoryStatus::Merged));
    // Another project's items.
    let mut other = story("SH-7", None, StoryStatus::Queued);
    other.item.project = "other".to_owned();
    items.push(other);
    let mut other_epic = epic("SH-1", EpicStatus::Done);
    other_epic.item.project = "other".to_owned();
    items.push(other_epic);
    let files = render(&items, &repo()?);
    let all: String = files.values().cloned().collect();
    for gone in ["SH-99", "SH-98", "SH-97", "SH-7", "merged", "done"] {
        assert!(!all.contains(gone), "{gone} was rendered:\n{all}");
    }
    assert!(!files.contains_key("_state/web/SH-9.toml"));
    // Everything left over is what the plain snapshot renders.
    assert_eq!(files, render(&snapshot(), &repo()?));
    assert!(all.contains("SH-2") && all.contains("SH-5"));
    Ok(())
}

// AC: TU-02.3
#[test]
fn rendered_repo_passes_check() -> TestResult {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("repo");
    copy_dir(&fixture(), &root)?;
    let files = render(&snapshot(), &read(&root)?);
    for (path, text) in &files {
        let target = root.join(path);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(target, text)?;
    }
    let repo = read(&root)?;
    assert_eq!(repo.state_mirrors.len(), 2);
    let findings = check(&repo);
    let bad: Vec<_> = findings
        .iter()
        .filter(|f| f.rule == Rule::BrokenReference || f.severity == Severity::Error)
        .collect();
    assert!(bad.is_empty(), "{bad:#?}");
    Ok(())
}
