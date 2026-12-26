//! The planning copy: which files a role may read, and copying them (P05 R-i).

use std::path::{Path, PathBuf};

use loom_core::kit::Role;
use loom_plan::copy::{CopyError, copy_into, files_for};
use loom_plan::{Initiative, PlanningRepo};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/valid")
}

fn valid() -> Result<PlanningRepo, Box<dyn std::error::Error>> {
    Ok(loom_plan::read(&root())?)
}

fn names(files: &[PathBuf]) -> Vec<String> {
    files
        .iter()
        .map(|f| f.to_string_lossy().replace('\\', "/"))
        .collect()
}

const CART: &str = "components/app/initiative-checkout/tickets/epic-cart";

#[test]
fn the_refiner_reads_story_plan_epic_directives_vision_and_canon() -> TestResult {
    let files = names(&files_for(&valid()?, Role::Refiner, "APP-2")?);
    let mut expected = vec![
        format!("{CART}/tickets/story-add-item.md"),
        format!("{CART}/tickets/story-add-item-plan.md"),
        format!("{CART}/epic-cart.md"),
        "directives/project.md".to_owned(),
        "components/app/directives/engineering.md".to_owned(),
        "components/app/directives/design.md".to_owned(),
        "vision.md".to_owned(),
        "canon/logo.png".to_owned(),
    ];
    expected.sort();
    assert_eq!(files, expected);
    Ok(())
}

// AC: TU-05.5
#[test]
fn the_implementer_reads_only_the_story_and_the_directives() -> TestResult {
    let files = names(&files_for(&valid()?, Role::Implementer, "APP-2")?);
    let mut expected = vec![
        format!("{CART}/tickets/story-add-item.md"),
        "directives/project.md".to_owned(),
        "components/app/directives/engineering.md".to_owned(),
        "components/app/directives/design.md".to_owned(),
    ];
    expected.sort();
    assert_eq!(files, expected);
    Ok(())
}

#[test]
fn a_backlog_story_has_no_epic_file() -> TestResult {
    let files = names(&files_for(&valid()?, Role::Refiner, "APP-7")?);
    assert!(files.contains(&"components/app/backlog/bug-total-rounding.md".to_owned()));
    assert!(!files.iter().any(|f| f.contains("epic-")));
    Ok(())
}

#[test]
fn an_unknown_key_is_an_error() -> TestResult {
    let err = files_for(&valid()?, Role::Refiner, "NOPE-1").err();
    assert!(matches!(err, Some(CopyError::UnknownItem(k)) if k == "NOPE-1"));
    Ok(())
}

#[test]
fn the_slicer_gets_a_clone_not_a_selection() -> TestResult {
    let err = files_for(&valid()?, Role::Slicer, "APP-2").err();
    assert!(matches!(
        err,
        Some(CopyError::UnsupportedRole(Role::Slicer))
    ));
    Ok(())
}

#[test]
fn copy_into_copies_exactly_the_files_keeping_relative_paths() -> TestResult {
    let files = files_for(&valid()?, Role::Implementer, "APP-2")?;
    let dest = tempfile::tempdir()?;
    copy_into(&root(), &files, dest.path())?;
    for f in &files {
        assert_eq!(
            std::fs::read(root().join(f))?,
            std::fs::read(dest.path().join(f))?
        );
    }
    let mut count = 0;
    let mut stack = vec![dest.path().to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                count += 1;
            }
        }
    }
    assert_eq!(count, files.len());
    Ok(())
}

#[test]
fn copy_into_refuses_paths_that_escape_the_root() -> TestResult {
    let dest = tempfile::tempdir()?;
    for bad in ["../secret", "/etc/passwd", "a/../../b"] {
        let err = copy_into(&root(), &[PathBuf::from(bad)], dest.path()).err();
        assert!(matches!(err, Some(CopyError::OutsideRoot(_))), "{bad}");
    }
    Ok(())
}

fn drop_story_files(initiative: &mut Initiative) {
    for epic in &mut initiative.epics {
        for story in &mut epic.stories {
            story.file = None;
        }
    }
    for story in &mut initiative.stories {
        story.file = None;
    }
    for child in &mut initiative.children {
        drop_story_files(child);
    }
}

#[test]
fn a_story_without_a_file_is_an_error_for_refiner_and_implementer() -> TestResult {
    let mut repo = valid()?;
    for component in &mut repo.components {
        if let Some(initiative) = &mut component.initiative {
            drop_story_files(initiative);
        }
    }
    for role in [Role::Refiner, Role::Implementer] {
        let err = files_for(&repo, role, "APP-2").err();
        assert!(
            matches!(err, Some(CopyError::NoStoryFile(ref k)) if k == "APP-2"),
            "{err:?}"
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn copy_into_refuses_a_symlinked_file() -> TestResult {
    let src = tempfile::tempdir()?;
    let secret = tempfile::tempdir()?;
    std::fs::write(secret.path().join("host.txt"), "host secret")?;
    std::os::unix::fs::symlink(secret.path().join("host.txt"), src.path().join("vision.md"))?;
    let dest = tempfile::tempdir()?;
    let err = copy_into(src.path(), &[PathBuf::from("vision.md")], dest.path()).err();
    assert!(matches!(err, Some(CopyError::Symlink(_))));
    assert!(!dest.path().join("vision.md").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_symlinked_canon_folder_is_refused() -> TestResult {
    let src = tempfile::tempdir()?;
    let outside = tempfile::tempdir()?;
    std::os::unix::fs::symlink(outside.path(), src.path().join("canon"))?;
    let mut repo = valid()?;
    repo.root = src.path().to_path_buf();
    let err = files_for(&repo, Role::Refiner, "APP-2").err();
    assert!(matches!(err, Some(CopyError::Symlink(_))));
    Ok(())
}
