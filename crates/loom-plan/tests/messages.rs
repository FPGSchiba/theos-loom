//! Class guard over the text of every finding: no run of spaces, no stray edge whitespace.
//! A `\` continuation in a string literal that is indented by hand puts such runs in a message.

use std::path::{Path, PathBuf};

use loom_plan::{check, read};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Every tree root: `valid`, each `invalid/*` and each `cases/*`.
fn trees() -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
    let mut roots = vec![fixtures().join("valid")];
    for group in ["invalid", "cases"] {
        for entry in std::fs::read_dir(fixtures().join(group))? {
            let path = entry?.path();
            if path.is_dir() {
                roots.push(path);
            }
        }
    }
    Ok(roots)
}

// AC: TU-01.2
#[test]
fn no_finding_message_has_a_run_of_spaces_or_edge_whitespace() -> TestResult {
    let mut checked = 0;
    for root in trees()? {
        let repo = read(&root)?;
        let mut all = repo.read_findings.clone();
        all.extend(check(&repo));
        for finding in all {
            let m = &finding.message;
            assert!(!m.contains("  "), "{}: two spaces in {m:?}", root.display());
            assert_eq!(m.trim(), m, "{}: edge whitespace in {m:?}", root.display());
            checked += 1;
        }
    }
    assert!(checked > 30, "only {checked} messages were checked");
    Ok(())
}
