//! The end-of-run checks per role (spec §4.2 R-k, R-l, R-m, R-u) on the worker's clone.
//!
//! The cases are in `role_cases/cases.rs`, shared with `loom`'s `role_views` test, which runs them
//! on a captured run as well. What only a clone can show stays here.

#[path = "role_cases/cases.rs"]
mod cases;

/// How the shared cases run a check: on the clone, through [`loom_run::check::CloneView`].
mod harness {
    pub use loom_run::check::{run, run_with};
}

use std::path::{Path, PathBuf};

use cases::{
    EPIC, FIXTURE, TestResult, commit_all, copy_tree, failures, git, init_repo, planning_copy,
    slicer_brief,
};

// AC: TU-04.2
#[test]
fn slicer_fails_closed_without_an_origin_head() -> TestResult {
    let dir = planning_copy()?;
    loom_plan::keys::assign(dir.path(), Some(EPIC))?;
    commit_all(dir.path())?;
    git(
        dir.path(),
        &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
    )?;
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    assert!(
        got.iter()
            .any(|f| f.starts_with("cannot tell which stories are new:")),
        "{got:?}"
    );
    Ok(())
}

// AC: TU-04.2
#[test]
fn slicer_fails_closed_when_the_output_is_not_the_root_of_its_clone() -> TestResult {
    let top = tempfile::tempdir()?;
    init_repo(top.path())?;
    let inner = top.path().join("planning");
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    copy_tree(&fixture, &inner)?;
    let got = failures(&slicer_brief(&inner), Path::new("."))?;
    assert!(
        got.iter()
            .any(|f| f.starts_with("the output folder is not the root of its clone:")),
        "{got:?}"
    );
    assert_eq!(got.len(), 1, "{got:?}");
    Ok(())
}
