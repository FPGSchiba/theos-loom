//! Provisioning `BMad`'s runtime from the kit (spec R-t).

use std::fs;
use std::path::{Path, PathBuf};

use loom_run::provision::{ProvisionError, provision};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn kit() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kit-min")
}

fn copy_with_config() -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    fs::create_dir_all(dir.path().join("_bmad/custom"))?;
    fs::write(dir.path().join("_bmad/config.toml"), "[core]\nx = 1\n")?;
    fs::write(dir.path().join("_bmad/custom/config.user.toml"), "y = 2\n")?;
    Ok(dir)
}

const SHARED: [&str; 10] = [
    "bmod_utils.py",
    "config_utils.py",
    "frontmatter.py",
    "knowledge.py",
    "list_templates.py",
    "render_skill.py",
    "resolve_config.py",
    "resolve_customization.py",
    "roster.py",
    "setup_check.py",
];

/// The expected (destination under `_bmad/`, source under the kit) pairs.
fn expected() -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = SHARED
        .iter()
        .map(|n| {
            (
                format!("scripts/{n}"),
                format!("skills/core-tools/bmad/scripts/{n}"),
            )
        })
        .collect();
    pairs.push((
        "method/scripts/tickets.py".into(),
        "skills/method/bmod-method/scripts/tickets.py".into(),
    ));
    pairs
}

#[test]
fn writes_exactly_the_runtime_files_and_keeps_config() -> TestResult {
    // AC: TU-04.2
    let copy = copy_with_config()?;
    let mut got = provision(copy.path(), &kit())?;
    let bmad = copy.path().join("_bmad");
    let mut want: Vec<PathBuf> = expected().iter().map(|(d, _)| bmad.join(d)).collect();
    want.sort();
    got.sort();
    assert_eq!(got, want);
    for (dest, src) in expected() {
        assert_eq!(fs::read(bmad.join(dest))?, fs::read(kit().join(src))?);
    }
    assert!(
        !bmad.join("scripts/setup.py").exists(),
        "setup.py stays in the skill"
    );
    assert_eq!(
        fs::read_to_string(bmad.join("config.toml"))?,
        "[core]\nx = 1\n"
    );
    assert_eq!(
        fs::read_to_string(bmad.join("custom/config.user.toml"))?,
        "y = 2\n"
    );
    Ok(())
}

#[test]
fn is_idempotent_and_replaces_stale_files() -> TestResult {
    // AC: TU-04.2
    let copy = copy_with_config()?;
    let first = provision(copy.path(), &kit())?;
    let stale = copy.path().join("_bmad/method/scripts/tickets.py");
    fs::write(&stale, "old version")?;
    let second = provision(copy.path(), &kit())?;
    assert_eq!(first, second);
    assert_eq!(
        fs::read(&stale)?,
        fs::read(kit().join("skills/method/bmod-method/scripts/tickets.py"))?
    );
    Ok(())
}

#[test]
fn a_missing_source_is_named() -> TestResult {
    // AC: TU-04.2
    let copy = copy_with_config()?;
    let kit = tempfile::tempdir()?;
    match provision(copy.path(), kit.path()) {
        Err(ProvisionError::Missing(p)) => {
            assert!(p.ends_with("bmod_utils.py"), "{}", p.display());
        }
        other => panic!("unexpected: {other:?}"),
    }
    Ok(())
}
