//! Behaviour tests of `origin: compliance` and the component mirror `_state/<component>/component.toml`.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use loom_core::component::{ComponentRef, ComponentSnapshot, ComponentStatus, PauseCause};
use loom_plan::mirror::render_components;
use loom_plan::model::{ComponentMirror, Origin};
use loom_plan::{Rule, Severity, check, read};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn valid() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/valid")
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

fn drift(rules: &[&str]) -> PauseCause {
    PauseCause::Drift {
        rules: rules
            .iter()
            .map(ToString::to_string)
            .collect::<BTreeSet<_>>(),
    }
}

fn snapshot(project: &str, component: &str, status: ComponentStatus) -> ComponentSnapshot {
    ComponentSnapshot {
        component: ComponentRef {
            project: project.to_owned(),
            component: component.to_owned(),
        },
        status,
    }
}

const PATH: &str = "_state/app/component.toml";

fn parse_err(text: &str) -> Result<loom_plan::Finding, Box<dyn std::error::Error>> {
    ComponentMirror::parse(PATH, text)
        .err()
        .ok_or_else(|| "expected a finding".into())
}

// AC: TU-06.4
#[test]
fn origin_compliance_parses() -> TestResult {
    let dir = tempfile::tempdir()?;
    let root = dir.path().join("repo");
    copy_dir(&valid(), &root)?;
    let baseline = check(&read(&root)?).len();
    fs::write(
        root.join("components/app/backlog/story-fix-drift.md"),
        "---
type: story
title: \"Fix the drift\"
origin: compliance
key: APP-90
---

# Fix the drift

## Requirements

1. **It is fixed**
   **Given** drift
   **When** the story runs
   **Then** the repo complies
",
    )?;
    let repo = read(&root)?;
    assert!(repo.read_findings.is_empty(), "{:#?}", repo.read_findings);
    let leaf = repo
        .components
        .iter()
        .flat_map(|c| &c.backlog)
        .find_map(|s| s.file.as_ref().filter(|f| f.front.origin.is_some()))
        .ok_or("no leaf with an origin")?;
    assert_eq!(leaf.front.origin, Some(Origin::Compliance));
    assert_eq!(check(&repo).len(), baseline, "{:#?}", check(&repo));
    Ok(())
}

// AC: TU-06.4
#[test]
fn component_mirror_round_trips() -> TestResult {
    let status = ComponentStatus::Active.with(drift(&["R3"]));
    let text = ComponentMirror::new(status.clone()).render()?;
    assert_eq!(
        ComponentMirror::parse(PATH, &text)
            .map_err(|f| f.message)?
            .status,
        status
    );
    let both = ComponentStatus::Active
        .with(PauseCause::Jann)
        .with(drift(&["R2", "R3"]));
    let text = ComponentMirror::new(both.clone()).render()?;
    assert_eq!(
        text,
        "format = 1\nstatus = \"paused\"\n\n[[causes]]\nkind = \"drift\"\nrules = [\"R2\", \"R3\"]\n\n\
         [[causes]]\nkind = \"jann\"\n"
    );
    assert_eq!(
        ComponentMirror::parse(PATH, &text)
            .map_err(|f| f.message)?
            .status,
        both
    );
    let active = ComponentMirror::new(ComponentStatus::Active).render()?;
    assert_eq!(active, "format = 1\nstatus = \"active\"\n");
    assert_eq!(
        ComponentMirror::parse(PATH, &active)
            .map_err(|f| f.message)?
            .status,
        ComponentStatus::Active
    );
    Ok(())
}

// AC: TU-06.4
#[test]
fn component_mirror_unknown_key_is_a_finding() -> TestResult {
    let f = parse_err("format = 1\nstatus = \"active\"\nbogus = 1\n")?;
    assert_eq!(f.rule, Rule::UnknownKey);
    assert!(
        f.message.contains("bogus") && f.message.contains(PATH),
        "{}",
        f.message
    );
    Ok(())
}

// AC: TU-06.4
#[test]
fn component_mirror_inconsistent_status_is_a_finding() -> TestResult {
    for text in [
        "format = 1\nstatus = \"active\"\n\n[[causes]]\nkind = \"jann\"\n",
        "format = 1\nstatus = \"paused\"\n",
        "format = 1\nstatus = \"paused\"\n\n[[causes]]\nkind = \"jann\"\n\n[[causes]]\nkind = \"jann\"\n",
    ] {
        let f = parse_err(text)?;
        assert_eq!(f.rule, Rule::Parse, "{text}");
        assert!(f.message.contains(PATH), "{}", f.message);
    }
    Ok(())
}

// AC: TU-06.4
#[test]
fn render_skips_unknown_components() -> TestResult {
    let repo = read(&valid())?;
    let paused = ComponentStatus::Active.with(PauseCause::RedMain);
    let files = render_components(
        &[
            snapshot("shop", "app", paused.clone()),
            snapshot("shop", "gone", paused.clone()),
            snapshot("other", "api", paused),
            snapshot("shop", "api", ComponentStatus::Active),
        ],
        &repo,
    );
    assert_eq!(
        files.keys().map(String::as_str).collect::<Vec<_>>(),
        ["_state/api/component.toml", "_state/app/component.toml"]
    );
    assert_eq!(
        files["_state/api/component.toml"],
        "format = 1\nstatus = \"active\"\n"
    );
    Ok(())
}

// AC: TU-06.4
#[test]
fn component_toml_in_state_is_not_an_epic_mirror() -> TestResult {
    let repo = read(&valid())?;
    let [epic] = repo.state_mirrors.as_slice() else {
        return Err("expected one epic mirror".into());
    };
    assert_eq!(epic.path, "_state/app/APP-1.toml");
    let [component] = repo.component_mirrors.as_slice() else {
        return Err("expected one component mirror".into());
    };
    assert_eq!(
        (component.path.as_str(), component.component.as_str()),
        (PATH, "app")
    );
    assert_eq!(
        component.mirror.status,
        ComponentStatus::Active
            .with(drift(&["R2", "R3"]))
            .with(PauseCause::Jann)
    );
    assert!(repo.read_findings.is_empty(), "{:#?}", repo.read_findings);
    let errors: Vec<_> = check(&repo)
        .into_iter()
        .filter(|f| f.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
    Ok(())
}
