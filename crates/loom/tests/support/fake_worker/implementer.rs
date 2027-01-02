//! The implementer: writes a test tagged `AC: <id>` for every criterion, logs the subagent starts
//! the check wants, commits, pushes the story branch and opens a pull request with the fake `gh`.

use std::path::Path;
use std::process::Command;

use loom_core::kit::Role;
use loom_run::dispatch::{Entry, Template, append};
use serde_json::{Value, json};

use crate::{Ctx, git, stream};

/// The file of the tagged tests.
const TESTS: &str = "tests/acceptance.rs";

/// The implementer's run.
pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    let work = std::env::current_dir().map_err(|e| e.to_string())?;
    let story = ctx.brief.story.clone().ok_or("the brief has no story")?;
    if ctx.script.does("tests") {
        let tests: Vec<String> = story
            .criteria
            .iter()
            .enumerate()
            .map(|(n, c)| {
                format!(
                    "// AC: {}
#[test]
fn criterion_{n}() {{}}
",
                    c.id
                )
            })
            .collect();
        let text = tests.join(
            "
",
        );
        std::fs::create_dir_all(work.join("tests")).map_err(|e| e.to_string())?;
        std::fs::write(work.join(TESTS), text).map_err(|e| e.to_string())?;
        stream::say("the tests are written")?;
        ctx.report.step("tests");
    }
    if ctx.script.does("dispatches") {
        for template in [Template::TaskImplementer, Template::TaskReviewer] {
            let entry = Entry::now(Role::Implementer, template, true).map_err(|e| e.to_string())?;
            append(&work, &entry).map_err(|e| e.to_string())?;
        }
        ctx.report.step("dispatches");
    }
    if ctx.script.does("commit") {
        git::commit(&work, &[TESTS], "test: tag the acceptance criteria")?;
        ctx.report.step("commit");
    }
    let branch = git::run(&work, &["rev-parse", "--abbrev-ref", "HEAD"])?;
    if ctx.script.main_moves {
        git::run(&work, &["checkout", "-q", "-b", "somebody", "origin/main"])?;
        let text = ctx.brief.run_id.to_string();
        std::fs::write(work.join("elsewhere.txt"), text).map_err(|e| e.to_string())?;
        git::commit(&work, &["elsewhere.txt"], "somebody else changed main")?;
        git::run(&work, &["push", "-q", "origin", "somebody:main"])?;
        git::run(&work, &["checkout", "-q", &branch])?;
        git::run(
            &work,
            &["merge", "-q", "-m", "chore: merge main", "somebody"],
        )?;
        ctx.report.step("merge");
    }
    if ctx.script.does("push") {
        git::run(&work, &["push", "-q", "-u", "origin", "HEAD"])?;
        ctx.report.step("push");
    }
    if ctx.script.does("pr") {
        let base = ctx.script.base.clone().unwrap_or_else(|| "main".to_owned());
        let head = match &ctx.script.pr_head {
            Some(head) => head.clone(),
            None => git::run(&work, &["rev-parse", "HEAD"])?,
        };
        let number = open_pr(
            &work,
            &head,
            &base,
            &branch,
            &story.key,
            &ctx.brief.run_id.to_string(),
        )?;
        stream::tool(
            "Bash",
            &json!({"command": "gh pr create"}),
            &format!("#{number}"),
        )?;
        ctx.report.set("pr", json!(number));
        ctx.report.step("pr");
    }
    Ok(())
}

/// Opens the pull request with `gh pr create` and leaves its facts where the fake `gh` reads them
/// (`FAKE_GH_STATE`, under its number, its branch and `current`); returns its number.
fn open_pr(
    work: &Path,
    head: &str,
    base: &str,
    branch: &str,
    key: &str,
    run: &str,
) -> Result<u64, String> {
    let title = format!("feat: build {key}");
    let body = format!("Builds {key}.\n\nLoom-Story: {key}\nLoom-Run: {run}\n");
    let program = std::env::var("FAKE_CLAUDE_GH").unwrap_or_else(|_| "gh".to_owned());
    let out = Command::new(&program)
        .current_dir(work)
        .args([
            "pr", "create", "--base", base, "--head", branch, "--title", &title, "--body", &body,
        ])
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "gh pr create: {}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let printed = String::from_utf8_lossy(&out.stdout);
    let number: u64 = printed
        .trim()
        .rsplit('/')
        .next()
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| format!("no pull request number in {printed:?}"))?;
    let Ok(path) = std::env::var("FAKE_GH_STATE") else {
        return Ok(number);
    };
    let mut state: Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}));
    // What the fake `gh` already knows of the pull request (its remote, in remote mode) stays.
    let mut pr = state[number.to_string()].clone();
    if !pr.is_object() {
        pr = json!({});
    }
    for (name, value) in [
        ("number", json!(number)),
        ("state", json!("OPEN")),
        ("title", json!(title)),
        ("body", json!(body)),
        ("headRefName", json!(branch)),
        ("headRefOid", json!(head)),
        ("baseRefName", json!(base)),
    ] {
        pr[name] = value;
    }
    state[number.to_string()] = pr.clone();
    state[branch] = pr.clone();
    state["current"] = pr;
    std::fs::write(&path, state.to_string()).map_err(|e| format!("{path}: {e}"))?;
    Ok(number)
}
