//! The kit's hooks: `loom_run::hook` (spec R-i, R-j, R-u, §5.3).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use loom_core::kit::{
    BRIEF_FORMAT, Brief, BriefCriterion, BriefStory, DECIDER_TOOL, LOOM_POINTER, PLAN_ROOT,
    REMOVED_SKILLS, Role, WORKER_DISALLOWED_TOOLS,
};
use loom_core::run::RunId;
use loom_run::dispatch::{self, Openings, Template};
use loom_run::hook::{self, Event, HookEnv};
use serde_json::{Value, json};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn kit_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kit-min")
}

fn hooks_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/hooks")
}

/// A hook input fixture with its `cwd` set to the work tree.
fn fixture(name: &str, cwd: &Path) -> Result<String, Box<dyn std::error::Error>> {
    let mut value: Value = serde_json::from_str(&fs::read_to_string(hooks_dir().join(name))?)?;
    value["cwd"] = json!(cwd.to_string_lossy());
    Ok(value.to_string())
}

fn git(dir: &Path, args: &[&str]) -> TestResult {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into())
    }
}

/// A git work tree with a brief file for `role`; a refiner's design file does not exist.
struct Fixture {
    dir: tempfile::TempDir,
    brief: PathBuf,
}

impl Fixture {
    fn new(role: Role) -> Result<Self, Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        git(dir.path(), &["init", "-q"])?;
        let planned = role != Role::Slicer;
        let brief = Brief {
            format: BRIEF_FORMAT,
            role,
            run_id: RunId::new(),
            story_runs: Vec::new(),
            plan_root: PLAN_ROOT.into(),
            story: planned.then(|| BriefStory {
                key: "ED-12".into(),
                title: "Cart".into(),
                file: "stories/ED-12.md".into(),
                criteria: ["ED-12.1", "ED-12.2"]
                    .iter()
                    .map(|id| BriefCriterion {
                        id: (*id).into(),
                        text: "Given a cart, when x, then y".into(),
                    })
                    .collect(),
            }),
            design_path: planned.then(|| "docs/design.md".into()),
            plan_path: planned.then(|| "docs/plan.md".into()),
            output_dir: None,
            epic: None,
            decider_tool: DECIDER_TOOL.into(),
        };
        let path = dir.path().join("brief.json");
        fs::write(&path, serde_json::to_string(&brief)?)?;
        Ok(Self { dir, brief: path })
    }

    fn env(&self, role: Option<Role>) -> HookEnv {
        HookEnv {
            role,
            brief: Some(self.brief.clone()),
            plugin_root: Some(kit_dir()),
            work: self.dir.path().to_path_buf(),
        }
    }

    fn input(&self, name: &str) -> Result<String, Box<dyn std::error::Error>> {
        fixture(name, self.dir.path())
    }
}

fn parse(stdout: &str) -> Result<Value, Box<dyn std::error::Error>> {
    Ok(serde_json::from_str(stdout)?)
}

fn deny_reason(stdout: &str) -> Result<String, Box<dyn std::error::Error>> {
    let v = parse(stdout)?;
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "PreToolUse");
    assert_eq!(v["hookSpecificOutput"]["permissionDecision"], "deny");
    Ok(v["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .ok_or("no reason")?
        .to_owned())
}

fn context(stdout: &str) -> Result<String, Box<dyn std::error::Error>> {
    let v = parse(stdout)?;
    assert_eq!(v["hookSpecificOutput"]["hookEventName"], "SessionStart");
    Ok(v["hookSpecificOutput"]["additionalContext"]
        .as_str()
        .ok_or("no context")?
        .to_owned())
}

/// A design that passes the refiner check's decisions rule with no answered question.
const DESIGN: &str =
    "# Design\n\n## What exists\n\nThe crate x.\n\n## Decisions during refinement\n\nNone.\n";

const ROLES: [Role; 3] = [Role::Slicer, Role::Refiner, Role::Implementer];

// AC: TU-04.4
#[test]
fn disallowed_tools_are_denied_for_every_role() -> TestResult {
    let files = [
        ("ask-user-question.json", WORKER_DISALLOWED_TOOLS[0]),
        ("enter-plan-mode.json", WORKER_DISALLOWED_TOOLS[1]),
        ("exit-plan-mode.json", WORKER_DISALLOWED_TOOLS[2]),
    ];
    for role in ROLES {
        let fx = Fixture::new(role)?;
        for (file, tool) in files {
            let out = hook::handle(Event::PreToolUse, &fx.env(Some(role)), &fx.input(file)?);
            let reason = deny_reason(&out.stdout)?;
            assert!(reason.contains(DECIDER_TOOL), "{tool}: {reason}");
            assert!(reason.contains(tool), "{tool}: {reason}");
        }
    }
    Ok(())
}

// AC: TU-04.4
#[test]
fn without_a_role_every_event_prints_nothing() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let env = HookEnv {
        brief: None,
        plugin_root: None,
        ..fx.env(None)
    };
    for (event, file) in [
        (Event::SessionStart, "session-start.json"),
        (Event::PreToolUse, "ask-user-question.json"),
        (Event::Stop, "stop.json"),
    ] {
        assert_eq!(hook::handle(event, &env, &fx.input(file)?).stdout, "");
    }
    for event in [Event::SessionStart, Event::PreToolUse, Event::Stop] {
        assert_eq!(hook::handle(event, &env, "not json").stdout, "");
    }
    Ok(())
}

// AC: TU-04.3
#[test]
fn removed_skills_are_denied_with_the_pointer() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let env = fx.env(Some(Role::Refiner));
    for file in ["skill-prefixed.json", "skill-bare.json"] {
        let out = hook::handle(Event::PreToolUse, &env, &fx.input(file)?);
        assert_eq!(deny_reason(&out.stdout)?, LOOM_POINTER);
    }
    for name in REMOVED_SKILLS {
        for skill in [name.to_owned(), format!("loom-kit:{name}")] {
            let input = json!({
                "cwd": fx.dir.path(), "tool_name": "Skill", "tool_input": {"skill": skill}
            });
            let out = hook::handle(Event::PreToolUse, &env, &input.to_string());
            assert_eq!(deny_reason(&out.stdout)?, LOOM_POINTER, "{skill}");
        }
    }
    Ok(())
}

// AC: TU-04.3
#[test]
fn other_tools_and_skills_are_not_decided() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    for file in ["skill-allowed.json", "bash.json"] {
        let out = hook::handle(
            Event::PreToolUse,
            &fx.env(Some(Role::Refiner)),
            &fx.input(file)?,
        );
        assert_eq!(out.stdout, "");
    }
    Ok(())
}

fn agent_input(fx: &Fixture, tool: &str, prompt: &str) -> String {
    json!({
        "cwd": fx.dir.path(), "hook_event_name": "PreToolUse", "tool_name": tool,
        "tool_input": {"description": "d", "prompt": prompt}
    })
    .to_string()
}

fn prompt_of(template: Template) -> Result<String, Box<dyn std::error::Error>> {
    let openings = Openings::from_kit(&kit_dir())?;
    let phrase = openings.of(template).ok_or("no opening phrase")?;
    Ok(format!("Intro\n{phrase} and more.\nTail\n"))
}

const SKILL_FIRST: &str = "load the skill loom-kit:subagent-driven-development first (the Skill tool), then build each subagent's prompt from its templates (decision 0040)";

fn skill_input(fx: &Fixture, skill: &str) -> String {
    json!({
        "cwd": fx.dir.path(), "hook_event_name": "PreToolUse", "tool_name": "Skill",
        "tool_input": {"skill": skill}
    })
    .to_string()
}

/// The implementer's `Skill` call of the kit's `subagent-driven-development`, which is allowed.
fn load_sdd(fx: &Fixture, env: &HookEnv) {
    let out = hook::handle(
        Event::PreToolUse,
        env,
        &skill_input(fx, "loom-kit:subagent-driven-development"),
    );
    assert_eq!(out.stdout, "");
}

// AC: TU-04.6
#[test]
fn implementer_starts_are_denied_until_the_sdd_skill_is_loaded() -> TestResult {
    let fx = Fixture::new(Role::Implementer)?;
    let env = fx.env(Some(Role::Implementer));
    let start = agent_input(&fx, "Agent", &prompt_of(Template::TaskImplementer)?);
    let out = hook::handle(Event::PreToolUse, &env, &start);
    assert_eq!(deny_reason(&out.stdout)?, SKILL_FIRST);

    // another skill does not open the gate
    let other = skill_input(&fx, "loom-kit:brainstorming");
    assert_eq!(hook::handle(Event::PreToolUse, &env, &other).stdout, "");
    let out = hook::handle(Event::PreToolUse, &env, &start);
    assert_eq!(deny_reason(&out.stdout)?, SKILL_FIRST);

    load_sdd(&fx, &env);
    assert_eq!(hook::handle(Event::PreToolUse, &env, &start).stdout, "");
    let input = agent_input(&fx, "Agent", &prompt_of(Template::FinalReviewer)?);
    let out = hook::handle(Event::PreToolUse, &env, &input);
    assert_eq!(
        deny_reason(&out.stdout)?,
        "the whole-branch review is Loom's review service (P07); finish with the PR"
    );

    let got: Vec<_> = dispatch::read(fx.dir.path())?
        .iter()
        .map(|e| (e.template, e.allowed))
        .collect();
    assert_eq!(
        got,
        [
            (Template::TaskImplementer, false),
            (Template::TaskImplementer, false),
            (Template::TaskImplementer, true),
            (Template::FinalReviewer, false),
        ]
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn a_skills_log_write_failure_denies_in_implementer_mode() -> TestResult {
    let fx = Fixture::new(Role::Implementer)?;
    let env = fx.env(Some(Role::Implementer));
    // a directory where the log file belongs makes the write fail
    fs::create_dir_all(fx.dir.path().join(".git/loom/skills.jsonl"))?;
    let out = hook::handle(
        Event::PreToolUse,
        &env,
        &skill_input(&fx, "loom-kit:subagent-driven-development"),
    );
    assert!(deny_reason(&out.stdout)?.contains("skills log"));
    Ok(())
}

// AC: TU-04.6
#[test]
fn implementer_final_review_is_denied_and_task_review_is_logged() -> TestResult {
    let fx = Fixture::new(Role::Implementer)?;
    let env = fx.env(Some(Role::Implementer));
    load_sdd(&fx, &env);
    for tool in ["Agent", "Task"] {
        let input = agent_input(&fx, tool, &prompt_of(Template::FinalReviewer)?);
        let out = hook::handle(Event::PreToolUse, &env, &input);
        assert_eq!(
            deny_reason(&out.stdout)?,
            "the whole-branch review is Loom's review service (P07); finish with the PR"
        );
    }
    let input = agent_input(&fx, "Agent", &prompt_of(Template::TaskReviewer)?);
    assert_eq!(hook::handle(Event::PreToolUse, &env, &input).stdout, "");
    let input = agent_input(&fx, "Agent", "something else entirely");
    assert_eq!(hook::handle(Event::PreToolUse, &env, &input).stdout, "");

    let log = dispatch::read(fx.dir.path())?;
    let got: Vec<_> = log.iter().map(|e| (e.template, e.allowed)).collect();
    assert_eq!(
        got,
        [
            (Template::FinalReviewer, false),
            (Template::FinalReviewer, false),
            (Template::TaskReviewer, true),
            (Template::Other, true),
        ]
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn other_roles_may_start_any_subagent() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let input = agent_input(&fx, "Agent", &prompt_of(Template::FinalReviewer)?);
    let out = hook::handle(Event::PreToolUse, &fx.env(Some(Role::Refiner)), &input);
    assert_eq!(out.stdout, "");
    assert_eq!(dispatch::read(fx.dir.path())?.len(), 0);
    let input = agent_input(&fx, "Agent", &prompt_of(Template::TaskImplementer)?);
    let out = hook::handle(Event::PreToolUse, &fx.env(Some(Role::Refiner)), &input);
    assert_eq!(out.stdout, "");
    Ok(())
}

// AC: TU-04.4
// AC: TU-04.5
#[test]
fn session_start_carries_overlays_criteria_and_version() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let env = fx.env(Some(Role::Refiner));
    let out = hook::handle(Event::SessionStart, &env, &fx.input("session-start.json")?);
    let text = context(&out.stdout)?;
    for needle in [
        "COMMON-OVERLAY-TEXT",
        "REFINER-OVERLAY-TEXT",
        "ED-12.1",
        "ED-12.2",
        "docs/design.md",
        "docs/plan.md",
        "Story file: /plan/stories/ED-12.md",
        "Loom workflow kit 1.0.0",
    ] {
        assert!(text.contains(needle), "missing {needle}: {text}");
    }
    assert!(text.chars().count() < 10_000);
    Ok(())
}

// AC: TU-04.5
#[test]
fn session_start_cuts_a_long_overlay_and_says_so() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let root = tempfile::tempdir()?;
    fs::create_dir_all(root.path().join("overlay"))?;
    fs::create_dir_all(root.path().join(".claude-plugin"))?;
    fs::write(root.path().join("overlay/common.md"), "x".repeat(20_000))?;
    fs::write(root.path().join("overlay/refiner.md"), "R")?;
    fs::write(
        root.path().join(".claude-plugin/plugin.json"),
        r#"{"name":"loom-kit","version":"9.9.9"}"#,
    )?;
    let env = HookEnv {
        plugin_root: Some(root.path().to_path_buf()),
        ..fx.env(Some(Role::Refiner))
    };
    let out = hook::handle(Event::SessionStart, &env, &fx.input("session-start.json")?);
    let text = context(&out.stdout)?;
    assert!(text.chars().count() <= 10_000);
    // The overlay is "x" * 20000, a blank line and "R": 20003 characters, cut after `kept` of them.
    let kept = text.chars().take_while(|c| *c == 'x').count();
    assert!(kept > 0 && kept < 10_000);
    let notice = format!(
        "[The kit overlay was cut to {kept} of 20003 characters to fit the 10000 character limit.]"
    );
    assert!(text.contains(&notice), "{}", &text[kept..]);
    assert!(text.contains("ED-12.1") && text.contains("Loom workflow kit 9.9.9"));
    Ok(())
}

// AC: TU-04.4
#[test]
fn session_start_reports_what_is_missing() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let role = Some(Role::Refiner);
    let cases = [
        HookEnv {
            plugin_root: None,
            ..fx.env(role)
        },
        HookEnv {
            brief: None,
            ..fx.env(role)
        },
        HookEnv {
            plugin_root: Some(fx.dir.path().join("nope")),
            ..fx.env(role)
        },
    ];
    for env in cases {
        let out = hook::handle(Event::SessionStart, &env, &fx.input("session-start.json")?);
        assert_ne!(context(&out.stdout)?, "");
    }
    Ok(())
}

// AC: TU-04.6
#[test]
fn stop_blocks_three_times_then_lets_the_run_end() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let env = fx.env(Some(Role::Refiner));
    for _ in 0..3 {
        let out = hook::handle(Event::Stop, &env, &fx.input("stop.json")?);
        let v = parse(&out.stdout)?;
        assert_eq!(v["decision"], "block");
        let reason = v["reason"].as_str().ok_or("no reason")?;
        assert!(
            reason.contains("design missing: docs/design.md"),
            "{reason}"
        );
    }
    // The counter survives between calls, also when the CLI says the hook is active.
    let active = fx.input("stop-active.json")?;
    assert_eq!(hook::handle(Event::Stop, &env, &active).stdout, "");
    assert_eq!(
        hook::handle(Event::Stop, &env, &fx.input("stop.json")?).stdout,
        ""
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn stop_passes_when_the_check_passes() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let root = fx.dir.path();
    fs::create_dir_all(root.join("docs"))?;
    fs::write(root.join("docs/design.md"), DESIGN)?;
    let line = "Given a cart, when x, then y";
    fs::write(
        root.join("docs/plan.md"),
        format!("# Plan\n- ED-12.1 {line}\n- ED-12.2 {line}\n"),
    )?;
    git(root, &["add", "-A"])?;
    git(
        root,
        &[
            "-c",
            "user.email=t@e.c",
            "-c",
            "user.name=T",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "x",
        ],
    )?;
    let out = hook::handle(
        Event::Stop,
        &fx.env(Some(Role::Refiner)),
        &fx.input("stop.json")?,
    );
    assert_eq!(out.stdout, "");
    Ok(())
}

#[test]
fn a_format_1_brief_is_refused_naming_both_formats() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let mut brief: Value = serde_json::from_str(&fs::read_to_string(&fx.brief)?)?;
    brief["format"] = 1.into();
    fs::write(&fx.brief, brief.to_string())?;
    let env = fx.env(Some(Role::Refiner));
    let text =
        context(&hook::handle(Event::SessionStart, &env, &fx.input("session-start.json")?).stdout)?;
    assert!(
        text.contains("format 1") && text.contains("format 2"),
        "{text}"
    );
    Ok(())
}

// AC: TU-04.4
#[test]
fn malformed_input_in_worker_mode_denies_and_blocks() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let env = fx.env(Some(Role::Refiner));
    let bad = fs::read_to_string(hooks_dir().join("malformed.txt"))?;
    for stdin in [bad.clone(), String::new(), fx.input("no-tool-name.json")?] {
        let reason = deny_reason(&hook::handle(Event::PreToolUse, &env, &stdin).stdout)?;
        assert_ne!(reason, "");
    }
    // Stop blocks on malformed input, counting toward the three.
    for _ in 0..3 {
        let v = parse(&hook::handle(Event::Stop, &env, &bad).stdout)?;
        assert_eq!(v["decision"], "block");
    }
    assert_eq!(hook::handle(Event::Stop, &env, &bad).stdout, "");
    let text = context(&hook::handle(Event::SessionStart, &env, &bad).stdout)?;
    assert_ne!(text, "");
    Ok(())
}

// AC: TU-04.4
#[test]
fn missing_brief_in_worker_mode_denies_and_blocks() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let env = HookEnv {
        brief: None,
        ..fx.env(Some(Role::Refiner))
    };
    let out = hook::handle(Event::PreToolUse, &env, &fx.input("bash.json")?);
    assert_ne!(deny_reason(&out.stdout)?, "");
    let v = parse(&hook::handle(Event::Stop, &env, &fx.input("stop.json")?).stdout)?;
    assert_eq!(v["decision"], "block");
    Ok(())
}

// AC: TU-04.3
#[test]
fn skill_names_are_normalised_and_odd_skill_input_is_denied() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let env = fx.env(Some(Role::Refiner));
    let call = |tool_input: Value| {
        let input = json!({"cwd": fx.dir.path(), "tool_name": "Skill", "tool_input": tool_input});
        hook::handle(Event::PreToolUse, &env, &input.to_string())
    };
    for skill in [
        "/bmad-build",
        " loom-kit:bmad-build ",
        "/loom-kit:bmad-code-review",
    ] {
        let out = call(json!({"skill": skill}));
        assert_eq!(deny_reason(&out.stdout)?, LOOM_POINTER, "{skill}");
    }
    for odd in [
        json!("bmad-build"),
        json!({}),
        json!({"skill": 7}),
        Value::Null,
    ] {
        let reason = deny_reason(&call(odd.clone()).stdout)?;
        assert!(
            reason.starts_with("malformed hook input"),
            "{odd}: {reason}"
        );
    }
    Ok(())
}

// AC: TU-04.6
#[test]
fn implementer_without_a_plugin_root_cannot_start_subagents() -> TestResult {
    let fx = Fixture::new(Role::Implementer)?;
    let env = HookEnv {
        plugin_root: None,
        ..fx.env(Some(Role::Implementer))
    };
    let input = agent_input(&fx, "Agent", &prompt_of(Template::TaskReviewer)?);
    let reason = deny_reason(&hook::handle(Event::PreToolUse, &env, &input).stdout)?;
    assert!(reason.contains("CLAUDE_PLUGIN_ROOT"), "{reason}");
    let no_prompt = json!({"cwd": fx.dir.path(), "tool_name": "Agent", "tool_input": {}});
    let out = hook::handle(
        Event::PreToolUse,
        &fx.env(Some(Role::Implementer)),
        &no_prompt.to_string(),
    );
    assert!(deny_reason(&out.stdout)?.starts_with("malformed hook input"));
    Ok(())
}

// AC: TU-04.6
#[test]
fn stop_uses_the_top_level_of_the_clone_when_cwd_is_a_subdirectory() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let root = fx.dir.path();
    fs::create_dir_all(root.join("docs"))?;
    fs::write(root.join("docs/design.md"), DESIGN)?;
    let line = "Given a cart, when x, then y";
    fs::write(
        root.join("docs/plan.md"),
        format!(
            "# Plan
- ED-12.1 {line}
- ED-12.2 {line}
"
        ),
    )?;
    git(root, &["add", "-A"])?;
    git(
        root,
        &[
            "-c",
            "user.email=t@e.c",
            "-c",
            "user.name=T",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "x",
        ],
    )?;
    let input = fixture("stop.json", &root.join("docs"))?;
    assert_eq!(
        hook::handle(Event::Stop, &fx.env(Some(Role::Refiner)), &input).stdout,
        ""
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn stop_without_a_usable_counter_blocks_once_then_follows_the_cli_flag() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let not_a_repo = tempfile::tempdir()?;
    let env = fx.env(Some(Role::Refiner));
    let first = fixture("stop.json", not_a_repo.path())?;
    let v = parse(&hook::handle(Event::Stop, &env, &first).stdout)?;
    assert_eq!(v["decision"], "block");
    // The CLI says the hook already blocked: allow, nothing is counted.
    let again = fixture("stop-active.json", not_a_repo.path())?;
    assert_eq!(hook::handle(Event::Stop, &env, &again).stdout, "");
    // And it is not sticky: a fresh stop blocks again.
    let v = parse(&hook::handle(Event::Stop, &env, &first).stdout)?;
    assert_eq!(v["decision"], "block");
    Ok(())
}

const FIXTURE: &str = "../loom-plan/tests/fixtures/keys/new-stories";
const EPIC: &str = "components/app/initiative-shop/tickets/epic-cart";
const EPIC_FILE: &str = "components/app/initiative-shop/tickets/epic-cart/epic-cart.md";
const NEW_A: &str = "components/app/initiative-shop/tickets/epic-cart/tickets/story-new-a.md";
const NEW_Z: &str = "components/app/initiative-shop/tickets/epic-cart/tickets/story-new-z.md";
const DRAFT: &str = "components/app/initiative-shop/tickets/epic-cart/tickets/story-draft.md";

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

/// Commits everything in `dir`, as the slicer does with its stories.
fn commit_all(dir: &Path) -> TestResult {
    git(dir, &["add", "-A"])?;
    git(
        dir,
        &[
            "-c",
            "user.email=t@e.c",
            "-c",
            "user.name=T",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "x",
        ],
    )
}

/// A planning copy whose two new stories are untracked files, as a slicer leaves it.
fn planning_copy() -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    planning_copy_with(None)
}

/// [`planning_copy`]; with `seed_draft` the seed also holds a keyless story of the epic, as a
/// decider's draft in a non-ready epic, with the given extra front matter lines (such as
/// `status: dropped`).
fn planning_copy_with(
    seed_draft: Option<&str>,
) -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    copy_tree(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE),
        dir.path(),
    )?;
    let new_a = fs::read_to_string(dir.path().join(NEW_A))?;
    let new_z = fs::read_to_string(dir.path().join(NEW_Z))?;
    fs::remove_file(dir.path().join(NEW_A))?;
    fs::remove_file(dir.path().join(NEW_Z))?;
    if let Some(extra) = seed_draft {
        fs::write(
            dir.path().join(DRAFT),
            new_z
                .replace("story-new-z", "story-draft")
                .replace(
                    "id: 3
", "id: 9
",
                )
                .replace(
                    "parent: epic-cart
",
                    &format!(
                        "parent: epic-cart
{extra}"
                    ),
                ),
        )?;
    }
    git(dir.path(), &["init", "-q"])?;
    commit_all(dir.path())?;
    // The seed: an `origin/HEAD` at the committed state, as in a clone of the planning repo.
    git(dir.path(), &["remote", "add", "origin", "."])?;
    git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/seed", "HEAD"],
    )?;
    git(
        dir.path(),
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/seed",
        ],
    )?;
    fs::write(dir.path().join(NEW_A), new_a)?;
    fs::write(dir.path().join(NEW_Z), new_z)?;
    Ok(dir)
}

fn slicer_env(fx: &Fixture, plan: &Path) -> Result<HookEnv, Box<dyn std::error::Error>> {
    let brief = Brief {
        format: BRIEF_FORMAT,
        role: Role::Slicer,
        run_id: RunId::new(),
        story_runs: Vec::new(),
        plan_root: PLAN_ROOT.into(),
        story: None,
        design_path: None,
        plan_path: None,
        output_dir: Some(plan.display().to_string()),
        epic: Some(EPIC.into()),
        decider_tool: DECIDER_TOOL.into(),
    };
    fs::write(&fx.brief, serde_json::to_string(&brief)?)?;
    Ok(fx.env(Some(Role::Slicer)))
}

// AC: TU-04.2
#[test]
fn slicer_stop_gives_committed_stories_keys_then_asks_for_a_commit() -> TestResult {
    let fx = Fixture::new(Role::Slicer)?;
    let plan = planning_copy()?;
    // The slicer committed its stories, as its overlay tells it to.
    commit_all(plan.path())?;
    let env = slicer_env(&fx, plan.path())?;
    let out = hook::handle(Event::Stop, &env, &fx.input("stop.json")?);
    let story = fs::read_to_string(plan.path().join(NEW_A))?;
    assert!(
        story.contains("key: ED-") && story.contains("origin: sliced"),
        "{story}"
    );
    let v = parse(&out.stdout)?;
    assert_eq!(v["decision"], "block");
    let reason = v["reason"].as_str().ok_or("no reason")?;
    assert!(
        reason.contains("uncommitted changes in the output folder: commit them")
            && reason.contains("story-new-a.md"),
        "{reason}"
    );
    commit_all(plan.path())?;
    let out = hook::handle(Event::Stop, &env, &fx.input("stop.json")?);
    assert_eq!(out.stdout, "");
    Ok(())
}

// AC: TU-04.2
#[test]
fn slicer_stop_leaves_a_keyless_story_of_the_seed_alone() -> TestResult {
    let fx = Fixture::new(Role::Slicer)?;
    let plan = planning_copy_with(Some(""))?;
    commit_all(plan.path())?;
    let draft_before = fs::read(plan.path().join(DRAFT))?;
    let env = slicer_env(&fx, plan.path())?;
    let _ = hook::handle(Event::Stop, &env, &fx.input("stop.json")?);
    assert_eq!(fs::read(plan.path().join(DRAFT))?, draft_before);
    for added in [NEW_A, NEW_Z] {
        let story = fs::read_to_string(plan.path().join(added))?;
        assert!(
            story.contains("key: ED-") && story.contains("origin: sliced"),
            "{added}: {story}"
        );
    }
    Ok(())
}

// AC: TU-04.2
#[test]
fn slicer_stop_blocks_without_an_epic_in_the_brief() -> TestResult {
    let fx = Fixture::new(Role::Slicer)?;
    let plan = planning_copy()?;
    let env = slicer_env(&fx, plan.path())?;
    let mut brief: serde_json::Value = serde_json::from_str(&fs::read_to_string(&fx.brief)?)?;
    brief["epic"] = serde_json::Value::Null;
    fs::write(&fx.brief, brief.to_string())?;
    let out = hook::handle(Event::Stop, &env, &fx.input("stop.json")?);
    let v = parse(&out.stdout)?;
    assert_eq!(v["decision"], "block");
    let reason = v["reason"].as_str().ok_or("no reason")?;
    assert!(reason.contains("no epic"), "{reason}");
    Ok(())
}

// AC: TU-04.2
#[test]
fn slicer_stop_blocks_when_the_keys_cannot_be_assigned() -> TestResult {
    let fx = Fixture::new(Role::Slicer)?;
    let plan = planning_copy()?;
    let epic = fs::read_to_string(plan.path().join(EPIC_FILE))?.replace(
        "key: ED-4
",
        "",
    );
    fs::write(plan.path().join(EPIC_FILE), epic)?;
    let env = slicer_env(&fx, plan.path())?;
    let out = hook::handle(Event::Stop, &env, &fx.input("stop.json")?);
    let v = parse(&out.stdout)?;
    assert_eq!(v["decision"], "block");
    let reason = v["reason"].as_str().ok_or("no reason")?;
    assert!(
        reason.starts_with("cannot give the new stories their keys:"),
        "{reason}"
    );
    Ok(())
}

/// The second Stop output, and the seed story's bytes before and after the first run.
type StopRun = (String, Vec<u8>, Vec<u8>);

/// Every file of a tree with its bytes.
type Snapshot = Vec<(PathBuf, Vec<u8>)>;

/// Runs the Stop hook on a planning copy that holds a keyless story of the seed, commits what the
/// hook left, and returns the second hook output with the seed story's bytes before and after.
fn stop_with_seed_story(extra: &str) -> Result<StopRun, Box<dyn std::error::Error>> {
    let fx = Fixture::new(Role::Slicer)?;
    let plan = planning_copy_with(Some(extra))?;
    commit_all(plan.path())?;
    let before = fs::read(plan.path().join(DRAFT))?;
    let env = slicer_env(&fx, plan.path())?;
    let _ = hook::handle(Event::Stop, &env, &fx.input("stop.json")?);
    commit_all(plan.path())?;
    let out = hook::handle(Event::Stop, &env, &fx.input("stop.json")?);
    let after = fs::read(plan.path().join(DRAFT))?;
    Ok((out.stdout, before, after))
}

// AC: TU-04.2
#[test]
fn slicer_stop_passes_with_a_dropped_keyless_story_in_the_seed() -> TestResult {
    let (stdout, before, after) = stop_with_seed_story(
        "status: dropped
",
    )?;
    assert_eq!(stdout, "");
    assert_eq!(before, after);
    Ok(())
}

// AC: TU-04.2
#[test]
fn slicer_stop_passes_with_a_keyless_draft_in_the_seed() -> TestResult {
    let (stdout, before, after) = stop_with_seed_story("")?;
    assert_eq!(stdout, "");
    assert_eq!(before, after);
    Ok(())
}

// AC: TU-04.2
#[test]
fn slicer_stop_writes_nothing_when_the_output_is_not_the_clone_root() -> TestResult {
    let fx = Fixture::new(Role::Slicer)?;
    let top = tempfile::tempdir()?;
    git(top.path(), &["init", "-q"])?;
    let inner = top.path().join("planning");
    copy_tree(&Path::new(env!("CARGO_MANIFEST_DIR")).join(FIXTURE), &inner)?;
    let snapshot = |dir: &Path| -> Result<Snapshot, Box<dyn std::error::Error>> {
        let mut files = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for entry in fs::read_dir(d)? {
                let path = entry?.path();
                if path.is_dir() {
                    todo.push(path);
                } else {
                    files.push((path.clone(), fs::read(&path)?));
                }
            }
        }
        files.sort();
        Ok(files)
    };
    let before = snapshot(&inner)?;
    let env = slicer_env(&fx, &inner)?;
    let out = hook::handle(Event::Stop, &env, &fx.input("stop.json")?);
    let v = parse(&out.stdout)?;
    assert_eq!(v["decision"], "block");
    let reason = v["reason"].as_str().ok_or("no reason")?;
    assert!(
        reason.contains("the output folder is not the root of its clone"),
        "{reason}"
    );
    assert_eq!(snapshot(&inner)?, before);
    Ok(())
}

/// A story file like the fixture's `story-new-z`, with another id, title and `parent` line.
fn extra_story(
    plan: &Path,
    id: u32,
    parent_line: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    Ok(fs::read_to_string(plan.join(NEW_Z))?
        .replace("story-new-z", &format!("story-extra-{id}"))
        .replace("id: 3\n", &format!("id: {id}\n"))
        .replace("parent: epic-cart\n", parent_line))
}

// AC: TU-04.2
#[test]
fn slicer_stop_passes_with_a_new_dropped_story_and_leaves_it_alone() -> TestResult {
    let fx = Fixture::new(Role::Slicer)?;
    let plan = planning_copy()?;
    let rel = "components/app/initiative-shop/tickets/epic-cart/tickets/story-extra-11.md";
    let dropped = extra_story(plan.path(), 11, "parent: epic-cart\nstatus: dropped\n")?;
    fs::write(plan.path().join(rel), &dropped)?;
    commit_all(plan.path())?;
    let env = slicer_env(&fx, plan.path())?;
    let _ = hook::handle(Event::Stop, &env, &fx.input("stop.json")?);
    commit_all(plan.path())?;
    let out = hook::handle(Event::Stop, &env, &fx.input("stop.json")?);
    assert_eq!(out.stdout, "");
    assert_eq!(fs::read_to_string(plan.path().join(rel))?, dropped);
    Ok(())
}

// AC: TU-04.2
#[test]
fn slicer_stop_names_a_new_story_outside_the_epic_and_does_not_key_it() -> TestResult {
    let fx = Fixture::new(Role::Slicer)?;
    let plan = planning_copy()?;
    let rel = "components/app/backlog/story-extra-12.md";
    let outside = extra_story(plan.path(), 12, "")?;
    fs::create_dir_all(plan.path().join("components/app/backlog"))?;
    fs::write(plan.path().join(rel), &outside)?;
    commit_all(plan.path())?;
    let env = slicer_env(&fx, plan.path())?;
    let out = hook::handle(Event::Stop, &env, &fx.input("stop.json")?);
    let v = parse(&out.stdout)?;
    assert_eq!(v["decision"], "block");
    let reason = v["reason"].as_str().ok_or("no reason")?;
    assert!(
        reason.contains("new story outside the brief's epic:") && reason.contains(rel),
        "{reason}"
    );
    assert!(!reason.contains("origin: sliced"), "{reason}");
    assert_eq!(fs::read_to_string(plan.path().join(rel))?, outside);
    Ok(())
}

// --- post-tool-use: builder-check answers (R-k) ---

/// The `PostToolUse` fixture of an `Agent` call with `prompt` and `response` as its answer.
fn post_input(
    fx: &Fixture,
    tool: &str,
    prompt: &str,
    response: Value,
) -> Result<String, Box<dyn std::error::Error>> {
    let mut value: Value = serde_json::from_str(&fx.input("post-tool-use-agent.json")?)?;
    value["tool_name"] = json!(tool);
    value["tool_input"]["prompt"] = json!(prompt);
    value["tool_response"] = response;
    Ok(value.to_string())
}

#[test]
fn post_tool_use_records_the_builder_check_answer_and_stays_silent() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let env = fx.env(Some(Role::Refiner));
    assert_eq!(
        dispatch::answers::latest_builder_check(fx.dir.path())?,
        None
    );
    let prompt = prompt_of(Template::BuilderCheck)?;
    // The fixture as the documentation shapes it: the text blocks of `content`.
    let input = fx.input("post-tool-use-agent.json")?;
    let mut value: Value = serde_json::from_str(&input)?;
    value["tool_input"]["prompt"] = json!(prompt);
    let out = hook::handle(Event::PostToolUse, &env, &value.to_string());
    assert_eq!(out.stdout, "");
    assert_eq!(
        dispatch::answers::latest_builder_check(fx.dir.path())?.as_deref(),
        Some("Ready to build: yes.\n\nNo blockers found.")
    );
    // The last one wins; a plain string response and the Task tool name count too.
    let input = post_input(
        &fx,
        "Task",
        &prompt,
        json!("Not ready: the design has a gap."),
    )?;
    assert_eq!(hook::handle(Event::PostToolUse, &env, &input).stdout, "");
    assert_eq!(
        dispatch::answers::latest_builder_check(fx.dir.path())?.as_deref(),
        Some("Not ready: the design has a gap.")
    );
    // The answer lines do not count as subagent starts.
    assert_eq!(dispatch::read(fx.dir.path())?.len(), 0);
    Ok(())
}

#[test]
fn post_tool_use_is_silent_for_other_templates_tools_and_without_a_role() -> TestResult {
    let fx = Fixture::new(Role::Refiner)?;
    let env = fx.env(Some(Role::Refiner));
    let builder = prompt_of(Template::BuilderCheck)?;
    let other = prompt_of(Template::TaskReviewer)?;
    let cases = [
        (Some(Role::Refiner), "Agent", other.as_str()),
        (Some(Role::Refiner), "Agent", "something else entirely"),
        (Some(Role::Refiner), "Bash", builder.as_str()),
        (None, "Agent", builder.as_str()),
    ];
    for (role, tool, prompt) in cases {
        let input = post_input(&fx, tool, prompt, json!("answer"))?;
        let out = hook::handle(Event::PostToolUse, &fx.env(role), &input);
        assert_eq!(out.stdout, "", "{role:?} {tool}");
    }
    assert_eq!(
        dispatch::answers::latest_builder_check(fx.dir.path())?,
        None
    );
    // Broken input and a missing plugin root never block: still nothing printed.
    assert_eq!(
        hook::handle(Event::PostToolUse, &env, "not json").stdout,
        ""
    );
    let mut no_root = fx.env(Some(Role::Refiner));
    no_root.plugin_root = None;
    let input = post_input(&fx, "Agent", &builder, json!("answer"))?;
    assert_eq!(
        hook::handle(Event::PostToolUse, &no_root, &input).stdout,
        ""
    );
    assert_eq!(hook::unusable(Event::PostToolUse, "why").stdout, "");
    Ok(())
}
