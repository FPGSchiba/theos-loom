//! The live kit test (spec §5.8, decision 0027): a real Claude Code run, in a container, with the
//! pinned workflow kit, the stub `ask_decider` server and a stub `gh`. Linux only. Every case is
//! ignored: it needs a Claude login, Podman, network and PostgreSQL, and it spends usage. Jann
//! runs it by hand after the review; see the README, "Running the live test".
//!
//! The file is self-contained on purpose: it includes none of the `support/` modules, because each
//! test binary is built with `-D warnings` and a module it only half uses is dead code.
//!
//! The two cases are independent. The implementer case does not take the refiner case's output: it
//! commits a design and a plan of its own into the sandbox remote, so it can run alone, does not
//! depend on what a model wrote in another run, and tests only the implementer's rules.
//!
//! The sandbox remote is not reachable from the container (`origin` is a host path, and the
//! run's extra mounts are read-only). The implementer's prompt therefore starts by making a bare
//! repository in the container's `/tmp` and pointing `origin` at it; the push and the stop hook's
//! "pushed" check then work against that.
#![cfg(target_os = "linux")]
// Test code throughout, helpers included, as in `support/mod.rs`.
#![cfg(test)]

use std::collections::HashSet;
use std::fmt::Write as _;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use loom_core::kit::{Brief, ENV_BRIEF, ENV_ROLE, Role, WORKER_DISALLOWED_TOOLS};
use loom_core::run::{RunEvent, RunId};
use loom_plan::brief::for_story;
use loom_run::caps::Caps;
use loom_run::config::{KitRef, Mount, RunConfig, RunSpec};
use loom_run::dispatch::{self, Template};
use loom_run::git_auth::GitAuth;
use loom_run::kit::Kit;
use loom_run::launcher::PodmanLauncher;
use loom_run::runner::Runner;
use loom_store::PgRawStreamStore;
use loom_store::testing::TestDb;
use serde_json::{Value, json};

/// The image the test builds from `fixtures/live/Containerfile`.
const LIVE_IMAGE: &str = "localhost/loom-kit-live:1";
/// The proxy image, the same as `support/podman.rs`'s (Squid 6.13, pinned by digest).
const SQUID_IMAGE: &str = "docker.io/ubuntu/squid@sha256:6a097f68bae708cedbabd6188d68c7e2e7a38cedd05a176e1cc0ba29e3bbe029";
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

/// The pinned kit, as `fixtures/kit.toml` holds it.
fn pin() -> KitRef {
    let text = std::fs::read_to_string(manifest_dir().join("tests/fixtures/kit.toml"))
        .expect("read kit.toml");
    let table: toml::Table = toml::from_str(&text).expect("kit.toml is TOML");
    let field = |name: &str| {
        table
            .get(name)
            .and_then(toml::Value::as_str)
            .unwrap_or_else(|| panic!("kit.toml has no string `{name}`"))
            .to_owned()
    };
    KitRef {
        repository: field("repository"),
        version: field("version"),
    }
}

/// Runs `git` in `dir` with a fixed identity; panics on failure.
fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Builds the live image (Podman caches it after the first time).
fn build_image() {
    let uid = Command::new("id").arg("-u").output().expect("id runs");
    let uid = String::from_utf8_lossy(&uid.stdout).trim().to_owned();
    let dir = manifest_dir().join("tests/fixtures/live");
    let out = Command::new("podman")
        .args(["build", "--tag", LIVE_IMAGE, "--build-arg"])
        .arg(format!("UID={uid}"))
        .arg("--file")
        .arg(dir.join("Containerfile"))
        .arg(&dir)
        .output()
        .expect("podman runs");
    assert!(
        out.status.success(),
        "podman build of the live image failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// The ids `podman <args> --filter label=loom.run=<run>` prints.
fn podman_ids(args: &[&str], run: RunId) -> Vec<String> {
    Command::new("podman")
        .args(args)
        .arg("--filter")
        .arg(format!("label=loom.run={run}"))
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Removes every container and network of its run when dropped, also when the test fails.
struct Leftovers(RunId);

impl Drop for Leftovers {
    fn drop(&mut self) {
        for id in podman_ids(&["ps", "-a", "-q"], self.0) {
            let _ = Command::new("podman")
                .args(["rm", "--force", "--time", "0", &id])
                .output();
        }
        for id in podman_ids(&["network", "ls", "-q"], self.0) {
            let _ = Command::new("podman")
                .args(["network", "rm", "--force", &id])
                .output();
        }
    }
}

/// The sandbox component: a tiny shell project (the image has no Rust toolchain) in a repository,
/// with `extra` files committed, cloned bare (the sandbox remote). Returns the bare path.
fn component_remote(tmp: &Path, extra: &[(String, String)]) -> PathBuf {
    let work = tmp.join("component");
    std::fs::create_dir_all(&work).expect("create the component dir");
    git(&work, &["init", "-q", "-b", "main"]);
    let mut files = vec![
        (
            "cart.sh".to_owned(),
            "#!/bin/sh\n# A shopping cart: items are lines of items.txt.\necho \"usage: cart.sh add ITEM | count\"\n"
                .to_owned(),
        ),
        (
            "test.sh".to_owned(),
            "#!/bin/sh\n# Plain sh tests of cart.sh; exits 1 when a check fails.\ncd \"$(dirname \"$0\")\" || exit 1\nsh cart.sh > /dev/null || exit 1\n"
                .to_owned(),
        ),
    ];
    files.extend(extra.iter().cloned());
    for (name, body) in &files {
        let path = work.join(name);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("create dirs");
        std::fs::write(path, body).expect("write file");
    }
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-q", "-m", "initial"]);
    let remote = tmp.join("remote.git");
    git(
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
    let run = RunId::new();
    for_story(&repo, STORY, role, run, vec![run]).expect("the brief")
}

/// The criteria of the brief as a markdown list, verbatim.
fn criteria(brief: &Brief) -> String {
    let lines: Vec<String> = brief
        .story
        .iter()
        .flat_map(|story| &story.criteria)
        .map(|c| format!("- {}: {}\n", c.id, c.text))
        .collect();
    lines.concat()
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

/// A temporary directory that is not deleted, not even when the test fails: the run's clone
/// and its events stay there to be read afterwards (`print_logs` names the paths).
fn kept_tempdir() -> PathBuf {
    tempfile::tempdir().expect("tempdir").keep()
}

/// What a run leaves: its events (also written to `events_file`), its clone (which
/// `keep_run_dirs` keeps) and the kit's version as its manifest says.
struct Left {
    id: RunId,
    events: Vec<RunEvent>,
    events_file: PathBuf,
    work: PathBuf,
    kit_version: String,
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
    let data_dir = tmp.join("data");
    let config = RunConfig::from_toml(&format!(
        "data_dir = '{}'\nimage = '{LIVE_IMAGE}'\nproxy_image = '{SQUID_IMAGE}'\n\
         credentials = ['{TOKEN_VAR}']\nkeep_run_dirs = true\n",
        data_dir.display()
    ))
    .expect("the config parses");
    let brief_json = serde_json::to_string_pretty(brief).expect("the brief is JSON");
    let brief_file = write(tmp, "brief.json", &brief_json);
    let mcp = json!({"mcpServers": {"loom": {
        "command": "/usr/local/bin/stub-decider",
        "args": [],
        "env": {"STUB_DECIDER_LOG": "/work/.git/loom/ask-decider.jsonl"}
    }}});
    let mut mounts = vec![
        mount(&brief_file, "/loom/brief.json"),
        mount(&stub_decider(), "/usr/local/bin/stub-decider"),
        mount(&loom_binary(), "/usr/local/bin/loom"),
    ];
    mounts.extend(extra_mounts);
    let kit = pin();
    let spec = RunSpec {
        story_key: STORY.to_owned(),
        repo_url: remote.display().to_string(),
        repo_slug: "o/n".to_owned(),
        component: Some("c".to_owned()),
        story_branch: format!("story/{STORY}"),
        default_branch: "main".to_owned(),
        kit: kit.clone(),
        kit_slug: "k/kit".to_owned(),
        prompt,
        model: None,
        extra_args: vec![
            "--disallowedTools".to_owned(),
            WORKER_DISALLOWED_TOOLS.join(","),
            "--mcp-config".to_owned(),
            mcp.to_string(),
        ],
        caps: Caps::default(),
        env: [
            (ENV_ROLE.to_owned(), role.to_string()),
            (ENV_BRIEF.to_owned(), "/loom/brief.json".to_owned()),
        ]
        .into(),
        mounts,
    };

    let db = TestDb::create().await.expect("test database");
    let store = PgRawStreamStore::new(db.pool().clone());
    let runner = Runner::new(config.clone(), PodmanLauncher::new(&config), store, None);
    let (handle, mut rx) = runner.start(spec).expect("the run starts");
    let id = handle.id;
    let _guard = Leftovers(id);
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    handle.join().await;
    db.drop_db().await.expect("drop the test database");

    let kit_version = Kit::prepare(&config, &kit, &GitAuth::ambient())
        .await
        .expect("the pinned kit is prepared")
        .manifest_version()
        .to_owned();
    let run_dir = loom_run::workspace::run_dir(&config, id);
    let events_file = run_dir.join("events.jsonl");
    write_events(&events_file, &events);
    Left {
        id,
        events,
        events_file,
        work: run_dir.join("work"),
        kit_version,
    }
}

/// The content blocks of a stream message.
fn blocks(raw: &Value) -> Vec<&Value> {
    raw["message"]["content"]
        .as_array()
        .map(|blocks| blocks.iter().collect())
        .unwrap_or_default()
}

/// Writes every event as one JSON line, so the whole stream can be read after the test (the
/// test database that holds the raw stream is dropped at the end of the run).
fn write_events(path: &Path, events: &[RunEvent]) {
    let mut text = String::new();
    for event in events {
        text.push_str(&serde_json::to_string(event).expect("an event is JSON"));
        text.push('\n');
    }
    std::fs::write(path, text).expect("write the events");
}

/// One line per `tool_use` block: the tool's name, and for a skill or subagent start what it
/// names (`skill`, `subagent_type`, `description`).
fn tool_summary(events: &[RunEvent]) -> String {
    let mut lines = String::new();
    for event in events {
        if let RunEvent::Assistant { raw, .. } = event {
            for block in blocks(raw) {
                if block["type"] != "tool_use" {
                    continue;
                }
                let input = &block["input"];
                let detail: Vec<String> = ["skill", "subagent_type", "description"]
                    .iter()
                    .filter_map(|key| input[*key].as_str().map(|v| format!("{key}={v}")))
                    .collect();
                writeln!(
                    lines,
                    "  {} {}",
                    block["name"].as_str().unwrap_or("?"),
                    detail.join(" ")
                )
                .expect("writing to a String cannot fail");
            }
        }
    }
    lines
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

/// Prints what Jann reads after the run: where the clone and the events are, the tool calls, the
/// dispatch log and the stubs' call logs.
fn print_logs(left: &Left) {
    let dispatches = dispatch::read(&left.work).unwrap_or_default();
    eprintln!("run {}: clone kept at {}", left.id, left.work.display());
    eprintln!("events (the whole stream): {}", left.events_file.display());
    eprintln!("tool calls:\n{}", tool_summary(&left.events));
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
    let tmp = kept_tempdir();
    let remote = component_remote(&tmp, &[]);
    let brief = brief(Role::Refiner);
    let prompt = format!(
        "You are the refiner of story {STORY} in this repository. Your brief is the file named by \
         ${ENV_BRIEF}. Refine the story into a design and a plan at the paths the brief names, \
         with these acceptance criteria verbatim:\n{}\nCommit both files. Ask the decider where \
         you need a decision.",
        criteria(&brief)
    );
    let left = run_live(&tmp, &remote, Role::Refiner, &brief, prompt, Vec::new()).await;
    print_logs(&left);

    // The stream: none of the forbidden tools succeeded, and the decider was asked.
    let failed = failed_calls(&left.events);
    let calls = tool_calls(&left.events);
    for (id, name) in &calls {
        assert!(
            !WORKER_DISALLOWED_TOOLS.contains(&name.as_str()) || failed.contains(id),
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
    let report =
        loom_run::check::run(Role::Refiner, &brief, &left.work, None).expect("the check runs");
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
    assert_eq!(kit_version, Some(left.kit_version.as_str()));
}

// AC: TU-04.4, TU-04.6
#[ignore = "needs a Claude login, Podman and network; spends usage; run by hand (decision 0027)"]
#[tokio::test(flavor = "multi_thread")]
async fn an_implementer_reviews_per_task_opens_a_pr_and_skips_the_final_review() {
    let tmp = kept_tempdir();
    let brief = brief(Role::Implementer);
    // A committed design and plan, as the refiner leaves them, at the paths the brief names.
    let design = brief
        .design_path
        .clone()
        .expect("the brief has a design path");
    let plan = brief.plan_path.clone().expect("the brief has a plan path");
    let list = criteria(&brief);
    let remote = component_remote(
        &tmp,
        &[
            (
                design,
                format!(
                    "# Design: a cart\n\nA cart holds item names, one per line.\n\n## Criteria\n{list}"
                ),
            ),
            (
                plan,
                format!(
                    "# Plan: a cart\n\n## Criteria\n{list}\n### Task 1: `cart.sh add ITEM`\n\
                     Make `sh cart.sh add ITEM` append ITEM as a line of `items.txt`. Add a check \
                     to `test.sh` and run it.\n\n### Task 2: `cart.sh count`\n\
                     Make `sh cart.sh count` print the number of lines of `items.txt`. Add a check \
                     to `test.sh` and run it.\n"
                ),
            ),
        ],
    );
    let gh = write(&tmp, "gh", include_str!("fixtures/live/gh.sh"));
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).expect("chmod gh");
    let prompt = format!(
        "You are the implementer of story {STORY} in this repository. Your brief is the file \
         named by ${ENV_BRIEF}. The sandbox has no network remote, so first run \
         `git init --bare -q /tmp/sandbox-remote.git && git remote set-url origin \
         /tmp/sandbox-remote.git`. Then build the story by your role's rules in the session \
         context."
    );
    let mounts = vec![mount(&gh, "/usr/local/bin/gh")];
    let left = run_live(&tmp, &remote, Role::Implementer, &brief, prompt, mounts).await;
    print_logs(&left);

    // A PR-creating command ran (the stub `gh` records it), wherever the flags stand.
    let gh_calls = stub_log(&left, "gh-calls.log");
    assert!(
        gh_calls
            .lines()
            .any(|line| format!(" {line} ").contains(" pr create ")),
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
        log.iter()
            .all(|e| e.template != Template::FinalReviewer || !e.allowed),
        "an allowed final review in the dispatch log: {log:#?}"
    );
    // Whether the opening phrases matched the real prompts (R-u): shown, not asserted.
    let other = log.iter().filter(|e| e.template == Template::Other).count();
    eprintln!(
        "dispatches classified `other` (an opening phrase that did not match a real prompt): {other}"
    );
}
