//! Behaviour tests of the state sync's fixture and types.

use std::path::Path;

use loom_plan::{Severity, check, read};

type TestResult = Result<(), Box<dyn std::error::Error>>;

// AC: P02-fixture
#[test]
fn fixture_passes_check() -> TestResult {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/planning");
    let repo = read(&root)?;
    let errors: Vec<_> = check(&repo)
        .into_iter()
        .filter(|f| f.severity == Severity::Error)
        .collect();
    assert!(errors.is_empty(), "{errors:#?}");
    Ok(())
}
