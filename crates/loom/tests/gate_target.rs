//! Which repository `loom audit` and `loom contract` look at, and what they say when the plan
//! does not name it.

use std::path::Path;

use loom::gate_target::{read_plan, resolve};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn planning_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../loom-gate/tests/fixtures/planning")
}

// AC: TU-06.2
#[test]
fn a_component_of_the_plan_names_its_repo_and_branch() -> Res<()> {
    let plan = read_plan(Some(&planning_root()))?.ok_or("no plan")?;
    let target = resolve("pass", Some(&plan))?;
    assert_eq!(target.repo.to_string(), "acme/pass");
    assert_eq!(target.url, "git@example.com:acme/pass.git");
    assert_eq!(target.component.as_deref(), Some("pass"));
    assert_eq!(target.branch.as_deref(), Some("main"));
    Ok(())
}

// AC: TU-06.2
#[test]
fn an_unknown_component_or_plan_is_named() -> Res<()> {
    assert!(read_plan(None)?.is_none());
    let missing = planning_root().join("no-such-folder");
    let message = format!("{:#}", read_plan(Some(&missing)).err().ok_or("no error")?);
    assert!(
        message.contains("cannot read the planning repo"),
        "{message}"
    );
    assert!(message.contains("no-such-folder"), "{message}");

    let plan = read_plan(Some(&planning_root()))?.ok_or("no plan")?;
    let message = format!(
        "{:#}",
        resolve("ghost", Some(&plan)).err().ok_or("no error")?
    );
    assert!(
        message.contains("the component `ghost` is not in the planning repo"),
        "{message}"
    );
    Ok(())
}
