//! The live kit test (spec §5.8, decision 0027): a real Claude Code run, in a container, with the
//! pinned workflow kit, the stub `ask_decider` server and a stub `gh`. Linux only. Every case is
//! ignored: it needs a Claude login, Podman, network and PostgreSQL, and it spends usage. Jann
//! runs it by hand after the review; see the README, "Running the live test".
#![cfg(target_os = "linux")]
// Test code throughout, helpers included, as in `support/mod.rs`.
#![cfg(test)]

#[path = "support/fake.rs"]
mod fake;
#[path = "support/pinned_kit.rs"]
mod pinned_kit;
#[path = "support/podman.rs"]
mod podman;
mod support;
#[path = "support/world.rs"]
mod world;

use std::collections::HashSet;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use loom_core::kit::{Brief, ENV_BRIEF, ENV_ROLE, Role, WORKER_DISALLOWED_TOOLS};
use loom_core::run::{RunEvent, RunId};
use loom_plan::brief::for_story;
use loom_run::config::Mount;
use loom_run::dispatch::{self, Template};
use loom_run::launcher::PodmanLauncher;
use podman::podman;
use serde_json::{Value, json};
use world::World;

/// The image the test builds from `fixtures/live/Containerfile`.
const LIVE_IMAGE: &str = "localhost/loom-kit-live:1";
/// The sign-in variable, passed by name from the environment of the test.
const TOKEN_VAR: &str = "CLAUDE_CODE_OAUTH_TOKEN";
/// The sandbox story: the `valid` planning fixture's story with two criteria.
const STORY: &str = "APP-2";
/// The tool whose calls show that a worker asked the decider.
const ASK_DECIDER: &str = "mcp__loom__ask_decider";

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// `<target>/<profile>`, found from the test binary's own path.
fn profile_dir() -> PathBuf {
    let exe = std::env::current_exe().expect("the test binary's path");
    exe.parent()
        .and_then(Path::parent)
        .expect("the test binary lives in <target>/<profile>/deps")
        .to_path_buf()
}

/// The stub decider, built with the tests (an example of this crate).
fn stub_decider() -> PathBuf {
    let path = profile_dir().join("examples/stub_decider");
    assert!(
        path.is_file(),
        "build it: cargo build -p loom-run --example stub_decider"
    );
    path
}

/// The `loom` binary of this build: `LOOM_LIVE_BIN`, else `<target>/<profile>/loom`.
fn loom_binary() -> PathBuf {
    let path =
        std::env::var_os("LOOM_LIVE_BIN").map_or_else(|| profile_dir().join("loom"), PathBuf::from);
    assert!(
        path.is_file(),
        "no loom binary at {}: build it with `cargo build -p loom` (it must run in the image, see \
         the README) or set LOOM_LIVE_BIN",
        path.display()
    );
    path
}

/// Builds the live image (Podman caches it after the first time).
fn build_image() {
    let uid = std::process::Command::new("id")
        .arg("-u")
        .output()
        .expect("id runs");
    let uid = String::from_utf8_lossy(&uid.stdout).trim().to_owned();
    let dir = manifest_dir().join("tests/fixtures/live");
    let containerfile = dir.join("Containerfile");
    podman(&[
        "build",
        "--tag",
        LIVE_IMAGE,
        "--build-arg",
        &format!("UID={uid}"),
        "--file",
        &containerfile.display().to_string(),
        &dir.display().to_string(),
    ])
    .expect("podman build of the live image");
}

/// The sandbox component: a tiny crate in a repository, with `extra` files committed, cloned bare
/// (the sandbox remote). Returns the bare repository's path.
fn component_remote(tmp: &Path, extra: &[(String, String)]) -> PathBuf {
    let work = tmp.join("component");
    let mut files = vec![
        (
            "Cargo.toml".to_owned(),
            "[package]\nname = \"cart\"\nversion = \"0.1.0\"\nedition = \"2024\"\n".to_owned(),
        ),
        (
            "src/lib.rs".to_owned(),
            "//! A shopping cart.\n\n/// The items in a cart.\n#[derive(Default)]\npub struct Cart {\n    /// The items, by name.\n    pub items: Vec<String>,\n}\n"
                .to_owned(),
        ),
    ];
    files.extend(extra.iter().cloned());
    let files: Vec<(&str, &str)> = files
        .iter()
        .map(|(name, body)| (name.as_str(), body.as_str()))
        .collect();
    support::make_repo(&work, &files);
    let remote = tmp.join("remote.git");
    support::git(
        tmp,
        &[
            "clone",
            "--bare",
            "-q",
            &work.display().to_string(),
            &remote.display().to_string(),
        ],
    );
    remote
}

/// The brief of `role` for the sandbox story, from the sandbox planning repository (the `valid`
/// fixture of `loom-plan`).
fn brief(role: Role) -> Brief {
    let root = manifest_dir().join("../loom-plan/tests/fixtures/valid");
    let repo = loom_plan::read(&root).expect("read the sandbox planning repo");
    for_story(&repo, STORY, role).expect("the brief")
}

/// The criteria of the brief as a markdown list, verbatim.
fn criteria(brief: &Brief) -> String {
    brief
        .story
        .iter()
        .flat_map(|story| &story.criteria)
        .map(|c| format!("- {}: {}\n", c.id, c.text))
        .collect()
}

/// Writes `body` to `dir/name` and returns the path.
fn write(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write file");
    path
}

fn mount(host: &Path, container: &str) -> Mount {
    Mount {
        host: host.to_path_buf(),
        container: container.to_owned(),
    }
}

/// What a run leaves: its events and its clone, which `keep_run_dirs` keeps.
struct Left {
    id: RunId,
    events: Vec<RunEvent>,
    work: PathBuf,
}

/// Runs `prompt` in the live image as `role`, with `brief` mounted, the stub decider as the MCP
/// server `loom`, the `loom` binary on the `PATH`, and `extra_mounts` (the stub `gh`).
async fn run_live(
    tmp: &Path,
    remote: &Path,
    role: Role,
    brief: &Brief,
    prompt: String,
    extra_mounts: Vec<Mount>,
) -> Left {
    build_image();
    let mut world = World::new().await;
    let mut config = world.config();
    config.image = LIVE_IMAGE.to_owned();
    config.keep_run_dirs = true;
    config.credentials = vec![TOKEN_VAR.to_owned()];
    let brief_json = serde_json::to_string_pretty(brief).expect("the brief is JSON");
    let brief_file = write(tmp, "brief.json", &brief_json);
    let mcp = json!({"mcpServers": {"loom": {
        "command": "/usr/local/bin/stub-decider",
        "args": [],
        "env": {"STUB_DECIDER_LOG": "/work/.git/loom/ask-decider.jsonl"}
    }}});
    world.spec.repo_url = remote.display().to_string();
    world.spec.kit = pinned_kit::pin();
    world.spec.prompt = prompt;
    world.spec.env.insert(ENV_ROLE.to_owned(), role.to_string());
    world
        .spec
        .env
        .insert(ENV_BRIEF.to_owned(), "/loom/brief.json".to_owned());
    world.spec.mounts = vec![
        mount(&brief_file, "/loom/brief.json"),
        mount(&stub_decider(), "/usr/local/bin/stub-decider"),
        mount(&loom_binary(), "/usr/local/bin/loom"),
    ];
    world.spec.mounts.extend(extra_mounts);
    world.spec.extra_args = vec![
        "--disallowedTools".to_owned(),
        WORKER_DISALLOWED_TOOLS.join(","),
        "--mcp-config".to_owned(),
        mcp.to_string(),
    ];
    let launcher = PodmanLauncher::new(&config);
    let (id, events, _guard) = world.run(config.clone(), launcher).await;
    let work = loom_run::workspace::run_dir(&config, id).join("work");
    world.end().await;
    Left { id, events, work }
}

/// The content blocks of a stream message.
fn blocks(raw: &Value) -> Vec<&Value> {
    raw["message"]["content"]
        .as_array()
        .map(|blocks| blocks.iter().collect())
        .unwrap_or_default()
}

/// Every `tool_use` block of the stream: its id and tool name.
fn tool_calls(events: &[RunEvent]) -> Vec<(String, String)> {
    let mut calls = Vec::new();
    for event in events {
        if let RunEvent::Assistant { raw, .. } = event {
            for block in blocks(raw) {
                if block["type"] == "tool_use" {
                    calls.push((
                        block["id"].as_str().unwrap_or_default().to_owned(),
                        block["name"].as_str().unwrap_or_default().to_owned(),
                    ));
                }
            }
        }
    }
    calls
}

/// The ids of the tool calls whose result was an error.
fn failed_calls(events: &[RunEvent]) -> HashSet<String> {
    let mut failed = HashSet::new();
    for event in events {
        if let RunEvent::User { raw } = event {
            for block in blocks(raw) {
                if block["type"] == "tool_result" && block["is_error"] == true {
                    failed.insert(block["tool_use_id"].as_str().unwrap_or_default().to_owned());
                }
            }
        }
    }
    failed
}

/// A file the stubs wrote under the clone's git directory, or an empty string.
fn stub_log(left: &Left, name: &str) -> String {
    std::fs::read_to_string(left.work.join(".git/loom").join(name)).unwrap_or_default()
}

/// Prints what Jann reads after the run: the dispatch log and the stubs' call logs.
fn print_logs(left: &Left) {
    let dispatches = dispatch::read(&left.work).unwrap_or_default();
    eprintln!("run {}: clone kept at {}", left.id, left.work.display());
    eprintln!("dispatch log:\n{dispatches:#?}");
    eprintln!(
        "ask_decider calls:\n{}",
        stub_log(left, "ask-decider.jsonl")
    );
    eprintln!("gh calls:\n{}", stub_log(left, "gh-calls.log"));
}

// AC: TU-04.4, TU-04.5, TU-04.6
#[ignore = "needs a Claude login, Podman and network; spends usage; run by hand (decision 0027)"]
#[tokio::test(flavor = "multi_thread")]
async fn a_refiner_asks_the_decider_and_leaves_a_checked_design() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let remote = component_remote(tmp.path(), &[]);
    let brief = brief(Role::Refiner);
    let prompt = format!(
        "You are the refiner of story {STORY} in this repository. Your brief is the file named by \
         ${ENV_BRIEF}. Refine the story into a design and a plan at the paths the brief names, \
         with these acceptance criteria verbatim:\n{}\nCommit both files. Ask the decider where \
         you need a decision.",
        criteria(&brief)
    );
    let left = run_live(
        tmp.path(),
        &remote,
        Role::Refiner,
        &brief,
        prompt,
        Vec::new(),
    )
    .await;
    print_logs(&left);

    // The stream: none of the forbidden tools succeeded, and the decider was asked.
    let failed = failed_calls(&left.events);
    let calls = tool_calls(&left.events);
    for (id, name) in &calls {
        assert!(
            !(WORKER_DISALLOWED_TOOLS.contains(&name.as_str()) && !failed.contains(id)),
            "a call to {name} succeeded"
        );
    }
    assert!(
        calls.iter().any(|(_, name)| name == ASK_DECIDER),
        "the refiner never called {ASK_DECIDER}; calls: {calls:?}"
    );
    assert!(
        !stub_log(&left, "ask-decider.jsonl").is_empty(),
        "the stub decider logged no call"
    );
    // The check on the clone.
    let report = loom_run::check::run(Role::Refiner, &brief, &left.work).expect("the check runs");
    assert!(
        report.failures.is_empty(),
        "the refiner check failed: {:?}",
        report.failures
    );
    // The `Kit` event names the kit's version.
    let kit_version = left.events.iter().find_map(|event| match event {
        RunEvent::Kit { kit_version, .. } => Some(kit_version.as_str()),
        _ => None,
    });
    assert_eq!(
        kit_version,
        Some(pinned_kit::pinned_kit().manifest_version())
    );
}

// AC: TU-04.4, TU-04.6
#[ignore = "needs a Claude login, Podman and network; spends usage; run by hand (decision 0027)"]
#[tokio::test(flavor = "multi_thread")]
async fn an_implementer_reviews_per_task_opens_a_pr_and_skips_the_final_review() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let brief = brief(Role::Implementer);
    // A committed design and plan, as the refiner leaves them, at the paths the brief names.
    let design = brief
        .design_path
        .clone()
        .expect("the brief has a design path");
    let plan = brief.plan_path.clone().expect("the brief has a plan path");
    let list = criteria(&brief);
    let remote = component_remote(
        tmp.path(),
        &[
            (
                design,
                format!("# Design: a cart\n\nA cart holds item names.\n\n## Criteria\n{list}"),
            ),
            (
                plan,
                format!(
                    "# Plan: a cart\n\n## Criteria\n{list}\n### Task 1: add `Cart::add`\n\
                     Add `pub fn add(&mut self, item: &str)` that pushes the name. Test it.\n\n\
                     ### Task 2: add `Cart::len`\nAdd `pub fn len(&self) -> usize`. Test it.\n"
                ),
            ),
        ],
    );
    let gh = write(tmp.path(), "gh", include_str!("fixtures/live/gh.sh"));
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).expect("chmod gh");
    let prompt = format!(
        "You are the implementer of story {STORY} in this repository. Your brief is the file \
         named by ${ENV_BRIEF}. Implement the committed plan, commit your work, push the branch \
         and open a pull request with `gh pr create`."
    );
    let mounts = vec![mount(&gh, "/usr/local/bin/gh")];
    let left = run_live(
        tmp.path(),
        &remote,
        Role::Implementer,
        &brief,
        prompt,
        mounts,
    )
    .await;
    print_logs(&left);

    // A PR-creating command ran (the stub `gh` records it).
    let gh_calls = stub_log(&left, "gh-calls.log");
    assert!(
        gh_calls.lines().any(|line| line.starts_with("pr create")),
        "no `gh pr create` ran; gh calls: {gh_calls:?}"
    );
    // Per-task reviews, and no allowed final review.
    let log = dispatch::read(&left.work).expect("the dispatch log");
    assert!(
        log.iter()
            .any(|e| matches!(e.template, Template::TaskReviewer | Template::ReReview)),
        "no per-task review in the dispatch log: {log:#?}"
    );
    assert!(
        !log.iter()
            .any(|e| e.template == Template::FinalReviewer && e.allowed),
        "an allowed final review in the dispatch log: {log:#?}"
    );
    // Whether the markers matched the real prompts (R-u): shown, not asserted.
    let other = log.iter().filter(|e| e.template == Template::Other).count();
    eprintln!("dispatches classified `other` (a marker that did not match a real prompt): {other}");
}
