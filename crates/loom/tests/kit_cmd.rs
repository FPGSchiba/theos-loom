//! `loom kit …` run as the built binary.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use loom_core::kit::{
    AskDecider, AskKind, BRIEF_FORMAT, Brief, BriefCriterion, BriefStory, DECIDER_TOOL, DecidedBy,
    DeciderReply, ENV_ROLE, Outcome, PLAN_ROOT, Role,
};
use loom_core::run::RunId;
use loom_run::decider_log::{self, LogEntry};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const CRITERION: &str = "Given a cart, when an item is added, then the total grows";

fn loom() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_loom"));
    command.env_remove(ENV_ROLE).env_remove("LOOM_BRIEF");
    command
}

fn hook(
    event: &str,
    role: Option<&str>,
    stdin: &str,
) -> Result<Output, Box<dyn std::error::Error>> {
    let mut command = loom();
    command
        .args(["kit", "hook", event])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(role) = role {
        command.env(ENV_ROLE, role);
    }
    let mut child = command.spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(stdin.as_bytes())?;
    Ok(child.wait_with_output()?)
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into())
    }
}

/// A repo with a committed design, and a plan that quotes the criterion unless `plan` says not.
fn refined(plan: &str) -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    git(root, &["init", "-q"])?;
    git(root, &["config", "user.email", "t@example.com"])?;
    git(root, &["config", "user.name", "T"])?;
    git(root, &["config", "commit.gpgsign", "false"])?;
    fs::write(
        root.join("design.md"),
        "# Design\n\n## What exists\n\nThe crate x.\n\n## Decisions during refinement\n\nNone.\n",
    )?;
    fs::write(root.join("plan.md"), plan)?;
    git(root, &["add", "-A"])?;
    git(root, &["commit", "-q", "-m", "x"])?;
    approve(root, &["design.md", "plan.md"])?;
    Ok(dir)
}

/// The decider approved each of `documents` while the clone was at its `HEAD`: the entries the
/// shim would have logged.
fn approve(root: &Path, documents: &[&str]) -> TestResult {
    let head = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "HEAD"])
        .output()?;
    let head = String::from_utf8(head.stdout)?.trim().to_owned();
    for document in documents {
        let ask = AskDecider {
            kind: AskKind::Approval,
            question: "ok?".into(),
            context: String::new(),
            options: Vec::new(),
            recommendation: None,
            reason: None,
            document: Some((*document).into()),
        };
        let reply = DeciderReply {
            outcome: Outcome::Approved,
            answer: "yes".into(),
            reasons: Vec::new(),
            decided_by: DecidedBy::StandIn,
        };
        decider_log::append(root, &LogEntry::replied(ask, reply).with_head(head.clone()))?;
    }
    Ok(())
}

fn write_brief(dir: &Path) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let brief = Brief {
        format: BRIEF_FORMAT,
        role: Role::Refiner,
        run_id: RunId::new(),
        story_runs: Vec::new(),
        plan_root: PLAN_ROOT.into(),
        story: Some(BriefStory {
            key: "ED-12".into(),
            title: "Cart".into(),
            file: "stories/ED-12.md".into(),
            criteria: vec![BriefCriterion {
                id: "ED-12.1".into(),
                text: "Given a cart, when an item is added, then the total grows".into(),
            }],
        }),
        design_path: Some("design.md".into()),
        plan_path: Some("plan.md".into()),
        output_dir: None,
        epic: None,
        decider_tool: DECIDER_TOOL.into(),
    };
    let path = dir.join("brief.json");
    fs::write(&path, serde_json::to_string(&brief)?)?;
    Ok(path)
}

fn check(work: &Path, brief: &Path) -> Result<Output, Box<dyn std::error::Error>> {
    Ok(loom()
        .args(["kit", "check", "--role", "refiner", "--brief"])
        .arg(brief)
        .arg("--work")
        .arg(work)
        .output()?)
}

// AC: TU-04.4
#[test]
fn pre_tool_use_denies_ask_user_question_for_a_refiner() -> TestResult {
    let input = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{}}"#;
    let out = hook("pre-tool-use", Some("refiner"), input)?;
    assert_eq!(out.status.code(), Some(0));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(
        json["hookSpecificOutput"]["permissionDecision"], "deny",
        "{json}"
    );
    Ok(())
}

// AC: TU-04.4
#[test]
fn an_unknown_role_denies_instead_of_passing_as_a_planning_session() -> TestResult {
    let out = hook("pre-tool-use", Some("boss"), "{}")?;
    assert_eq!(out.status.code(), Some(0));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(json["hookSpecificOutput"]["permissionDecision"], "deny");
    Ok(())
}

// AC: TU-04.4
#[test]
fn stop_without_a_role_prints_nothing() -> TestResult {
    let out = hook("stop", None, "{}")?;
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(out.stdout.len(), 0);
    Ok(())
}

// AC: TU-04.6
#[test]
fn check_exits_0_on_a_passing_refiner_fixture() -> TestResult {
    let dir = refined(&format!("# Plan\n- ED-12.1 {CRITERION}\n"))?;
    let brief = write_brief(dir.path())?;
    // The brief is untracked, which does not matter: only design and plan are checked.
    let out = check(dir.path(), &brief)?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    Ok(())
}

// AC: TU-04.6
#[test]
fn check_exits_1_and_prints_the_failure_on_a_failing_fixture() -> TestResult {
    let dir = refined("# Plan\n")?;
    let brief = write_brief(dir.path())?;
    let out = check(dir.path(), &brief)?;
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout)?,
        "fail: plan lacks ED-12.1 verbatim\n"
    );
    Ok(())
}

#[test]
fn check_exits_1_for_a_refiner_whose_plan_was_not_approved() -> TestResult {
    let dir = refined(&format!(
        "# Plan
- ED-12.1 {CRITERION}
"
    ))?;
    fs::remove_file(dir.path().join(".git/loom/ask-decider.jsonl"))?;
    approve(dir.path(), &["design.md"])?;
    let brief = write_brief(dir.path())?;
    let out = check(dir.path(), &brief)?;
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout)?,
        "fail: the plan plan.md is not approved: ask the decider for approval of it
"
    );
    Ok(())
}

// AC: TU-05.3
#[test]
fn check_takes_the_answered_count_from_the_flag() -> TestResult {
    let dir = refined(&format!(
        "# Plan
- ED-12.1 {CRITERION}
"
    ))?;
    let brief = write_brief(dir.path())?;
    let out = loom()
        .args([
            "kit",
            "check",
            "--role",
            "refiner",
            "--answered",
            "4",
            "--brief",
        ])
        .arg(&brief)
        .arg("--work")
        .arg(dir.path())
        .output()?;
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout)?,
        "fail: the decisions section lists 0 entries but 4 questions were answered
"
    );
    Ok(())
}

#[test]
fn the_stop_hook_blocks_a_refiner_whose_plan_was_not_approved() -> TestResult {
    let dir = refined(&format!(
        "# Plan
- ED-12.1 {CRITERION}
"
    ))?;
    fs::remove_file(dir.path().join(".git/loom/ask-decider.jsonl"))?;
    approve(dir.path(), &["design.md"])?;
    let brief = write_brief(dir.path())?;
    let mut child = loom()
        .args(["kit", "hook", "stop"])
        .env(ENV_ROLE, "refiner")
        .env("LOOM_BRIEF", &brief)
        .current_dir(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child.stdin.take().ok_or("no stdin")?.write_all(b"{}")?;
    let out = child.wait_with_output()?;
    let json: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(json["decision"], "block", "{json}");
    assert!(
        json["reason"]
            .as_str()
            .is_some_and(|r| r.contains("plan.md is not approved")),
        "{json}"
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn check_exits_2_for_an_unreadable_brief() -> TestResult {
    let dir = refined("# Plan\n")?;
    let out = check(dir.path(), &dir.path().join("missing.json"))?;
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr)?.contains("cannot read the brief"));
    Ok(())
}

// AC: TU-04.6
#[test]
fn schemas_writes_the_contract_schemas() -> TestResult {
    let dir = tempfile::tempdir()?;
    let out = loom().args(["kit", "schemas"]).arg(dir.path()).output()?;
    assert_eq!(out.status.code(), Some(0));
    for name in ["brief", "ask-decider", "decider-reply"] {
        assert!(dir.path().join(format!("{name}.json")).is_file(), "{name}");
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

// AC: TU-04.4
#[test]
fn an_unusable_role_is_a_decision_on_every_event() -> TestResult {
    for (event, needle) in [
        ("session-start", "Loom workflow kit error"),
        ("pre-tool-use", "\"deny\""),
        ("stop", "\"block\""),
    ] {
        let out = hook(event, Some("boss"), "{}")?;
        assert_eq!(out.status.code(), Some(0), "{event}");
        let text = String::from_utf8(out.stdout)?;
        assert!(
            text.contains(needle) && text.contains("unknown role"),
            "{event}: {text}"
        );
    }
    Ok(())
}

// AC: TU-04.2
#[test]
fn keys_prints_key_and_path_per_new_story() -> TestResult {
    let dir = tempfile::tempdir()?;
    let from =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../loom-plan/tests/fixtures/keys/new-stories");
    copy_tree(&from, dir.path())?;
    let out = loom().args(["kit", "keys"]).arg(dir.path()).output()?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let text = String::from_utf8(out.stdout)?;
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 2, "{text}");
    assert!(lines[0].starts_with("ED-8 ") && lines[0].ends_with("story-new-z.md"));
    assert!(lines[1].starts_with("ED-9 "));
    let missing = loom()
        .args(["kit", "keys"])
        .arg(dir.path().join("nope"))
        .output()?;
    assert_eq!(missing.status.code(), Some(2));
    Ok(())
}

// AC: TU-04.2
#[test]
fn keys_with_an_epic_only_numbers_that_epic() -> TestResult {
    let dir = tempfile::tempdir()?;
    let from =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../loom-plan/tests/fixtures/keys/two-epics");
    copy_tree(&from, dir.path())?;
    let epic = "components/app/initiative-shop/tickets/epic-cart";
    let out = loom()
        .args(["kit", "keys", "--epic", epic])
        .arg(dir.path())
        .output()?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let text = String::from_utf8(out.stdout)?;
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 1, "{text}");
    assert!(lines[0].starts_with("ED-5 ") && lines[0].contains("epic-cart"));
    Ok(())
}

// AC: TU-04.2
#[test]
fn provision_prints_the_written_paths() -> TestResult {
    let dir = tempfile::tempdir()?;
    fs::create_dir_all(dir.path().join("_bmad"))?;
    fs::write(dir.path().join("_bmad/config.toml"), "[core]\nx = 1\n")?;
    let kit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../loom-run/tests/fixtures/kit-min");
    let out = loom()
        .args(["kit", "provision"])
        .arg(dir.path())
        .arg("--kit")
        .arg(&kit)
        .output()?;
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    let text = String::from_utf8(out.stdout)?;
    assert!(
        text.lines().count() > 0 && text.contains("tickets.py"),
        "{text}"
    );
    for line in text.lines() {
        assert!(Path::new(line).is_file(), "{line}");
    }
    Ok(())
}

// AC: TU-04.6
#[test]
fn check_exits_2_when_the_brief_is_for_another_role() -> TestResult {
    let dir = refined(
        "# Plan
",
    )?;
    let brief = write_brief(dir.path())?;
    let out = loom()
        .args(["kit", "check", "--role", "slicer", "--brief"])
        .arg(&brief)
        .arg("--work")
        .arg(dir.path())
        .output()?;
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr)?.starts_with("loom: "));
    Ok(())
}

// AC: TU-04.2
#[test]
fn provision_exits_2_for_a_kit_that_is_not_there() -> TestResult {
    let dir = tempfile::tempdir()?;
    let out = loom()
        .args(["kit", "provision"])
        .arg(dir.path())
        .arg("--kit")
        .arg(dir.path().join("no-such-kit"))
        .output()?;
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8(out.stderr)?.starts_with("loom: "));
    Ok(())
}

// AC: TU-04.6
#[test]
fn schemas_exits_2_when_the_directory_is_a_file() -> TestResult {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("a-file");
    fs::write(&file, "x")?;
    let out = loom().args(["kit", "schemas"]).arg(&file).output()?;
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8(out.stderr)?.contains("cannot write schemas"));
    Ok(())
}

#[cfg(not(unix))]
#[test]
fn decider_says_it_runs_on_linux_only_elsewhere() -> TestResult {
    let out = loom()
        .args(["kit", "decider", "--socket", "s.sock", "--log", "l.jsonl"])
        .output()?;
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(String::from_utf8(out.stderr)?.contains("loom kit decider runs on Linux only"));
    Ok(())
}
