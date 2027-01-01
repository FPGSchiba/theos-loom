//! Runs in rootless Podman containers (TU-03.1, TU-03.3). Linux only (D2): on other systems this
//! file compiles to nothing.
#![cfg(target_os = "linux")]
// Test code throughout, helpers included, as in `support/mod.rs`.
#![cfg(test)]

#[path = "support/fake.rs"]
mod fake;
#[path = "support/lines.rs"]
mod lines;
#[path = "support/podman.rs"]
mod podman;
mod support;
#[path = "support/world.rs"]
mod world;

use std::collections::BTreeMap;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lines::fake_line;
use loom_core::fault::Place;
use loom_core::run::{RunEvent, RunId, StopCause};
use loom_run::git_auth::GitAuth;
use loom_run::launcher::{LaunchContext, LaunchError, Launcher, PodmanLauncher};
use loom_run::workspace::Workspace;
use podman::{assert_nothing_left, containers, launcher, podman, podman_config};
use serde_json::Value;
use world::{World, ended};

/// Long enough for a first pull of the test image.
const FIRST_EVENT: Duration = Duration::from_secs(300);

/// The fake's `report` line.
fn report(events: &[RunEvent]) -> Value {
    fake_line(events, "fake_report")
}

/// Podman's id of `image`.
fn image_id(image: &str) -> String {
    podman(&["image", "inspect", "--format", "{{.Id}}", image]).expect("podman image inspect runs")
}

/// Writes an executable shell script.
fn script(path: &Path, body: &str) {
    std::fs::write(path, body).expect("write the script");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

// AC: TU-03.1
#[tokio::test(flavor = "multi_thread")]
async fn a_run_starts_in_a_rootless_container_with_its_clone_and_kit() {
    let world = World::new().await;
    let config = world.config();
    let (id, events, _guard) = world.run(config.clone(), launcher(&config, "report")).await;

    assert_eq!(ended(&events), &StopCause::Completed, "{events:#?}");
    let report = report(&events);
    let uid = report["uid"].as_u64().expect("the uid is known");
    assert_ne!(uid, 0, "the CLI runs as root");
    assert_eq!(report["cwd"], "/work");
    assert_eq!(report["branch"], "story/ED-12");
    assert_eq!(report["kit_version"], "1.2.3");
    let image = events.iter().find_map(|event| match event {
        RunEvent::Image { id } => Some(id.clone()),
        _ => None,
    });
    assert_eq!(image, Some(image_id(&config.image)));
    assert_nothing_left(id);
    world.end().await;
}

// AC: TU-03.1
#[tokio::test(flavor = "multi_thread")]
async fn two_concurrent_runs_of_one_story_never_share_a_worktree() {
    let world = World::new().await;
    let config = world.config();
    let marking = || launcher(&config, "report").with_env("FAKE_MARK", "1");
    let ((one, first, _g1), (two, second, _g2)) = tokio::join!(
        world.run(config.clone(), marking()),
        world.run(config.clone(), marking()),
    );

    assert_ne!(one, two);
    assert_ne!(
        loom_run::workspace::run_dir(&config, one),
        loom_run::workspace::run_dir(&config, two)
    );
    let mut own = Vec::new();
    for events in [&first, &second] {
        assert_eq!(ended(events), &StopCause::Completed, "{events:#?}");
        let report = report(events);
        assert_eq!(report["cwd"], "/work");
        let mark = report["mark"].as_str().expect("a mark").to_owned();
        let marks: Vec<&str> = report["files"]
            .as_array()
            .expect("files")
            .iter()
            .filter_map(Value::as_str)
            .filter(|name| name.starts_with(".fake-mark-"))
            .collect();
        // Each run sees the file it wrote in /work, and never the other's.
        assert_eq!(marks, vec![mark.as_str()]);
        own.push(mark);
    }
    assert_ne!(own[0], own[1]);
    assert_nothing_left(one);
    assert_nothing_left(two);
    world.end().await;
}

// AC: TU-03.1
#[tokio::test(flavor = "multi_thread")]
async fn a_podman_that_is_not_rootless_is_refused() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let log = tmp.path().join("calls.log");
    let stand_in = tmp.path().join("podman");
    script(
        &stand_in,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$1\" in info) echo false ;; esac\n",
            log.display()
        ),
    );
    let mut config = podman_config(&tmp.path().join("data"));
    config.podman = stand_in.display().to_string();
    let repo = tmp.path().join("repo");
    support::make_repo(&repo, &[("a.txt", "a")]);
    let kit = loom_run::config::KitRef {
        repository: repo.display().to_string(),
        version: "main".to_owned(),
    };
    let run = RunId::new();
    let workspace = Workspace::prepare(
        &config,
        run,
        &support::spec(&repo, "story/x", kit),
        &GitAuth::ambient(),
    )
    .await
    .expect("the clone");
    let ctx = LaunchContext {
        run,
        workspace,
        kit: tmp.path().to_owned(),
        env: Vec::new(),
        vars: BTreeMap::default(),
        mounts: Vec::new(),
    };

    let result = PodmanLauncher::new(&config).start(ctx).await;

    assert!(
        matches!(result, Err(LaunchError::NotRootless)),
        "{:?}",
        result.map(|_| "a session")
    );
    let calls = std::fs::read_to_string(&log).expect("the stand-in ran");
    assert_eq!(
        calls.lines().collect::<Vec<_>>(),
        vec!["info --format {{.Host.Security.Rootless}}"],
        "nothing but the check ran"
    );
}

// AC: TU-03.3
#[tokio::test(flavor = "multi_thread")]
async fn cancelling_stops_the_process_tree_and_the_container_within_10_s() {
    let world = World::new().await;
    let config = world.config();
    let (handle, mut rx, _guard) = world.start(config.clone(), launcher(&config, "spawn"));
    let id = handle.id;
    let mut events = Vec::new();
    // Wait until the fake runs in the container and has started its children.
    loop {
        let event = tokio::time::timeout(FIRST_EVENT, rx.recv())
            .await
            .expect("the fake starts in time")
            .unwrap_or_else(|| panic!("the run ended early: {events:#?}"));
        let spawned = matches!(&event, RunEvent::Unknown { raw } if raw.contains("fake_spawn"));
        events.push(event);
        if spawned {
            break;
        }
    }
    assert_eq!(containers(id).len(), 2, "the container and its proxy run");

    let cancelled = Instant::now();
    handle.cancel();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    let elapsed = cancelled.elapsed();

    assert_eq!(ended(&events), &StopCause::Cancelled);
    assert!(elapsed < Duration::from_secs(10), "took {elapsed:?}");
    assert_nothing_left(id);
    handle.join().await;
    world.end().await;
}

// AC: TU-03.3
#[tokio::test(flavor = "multi_thread")]
async fn cancelling_during_the_start_aborts_it_within_10_s() {
    let world = World::new().await;
    // A stand-in Podman whose proxy never reports ready: the start waits on it.
    let log = world.tmp.path().join("podman-calls.log");
    let stand_in = world.tmp.path().join("podman");
    script(
        &stand_in,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$1\" in\n\
             info) echo true ;;\nrun) echo c0ffee ;;\nlogs) exec sleep 3600 ;;\nesac\n",
            log.display()
        ),
    );
    let mut config = world.config();
    config.podman = stand_in.display().to_string();
    let (handle, mut rx, _guard) = world.start(config.clone(), launcher(&config, "report"));
    let id = handle.id;
    let waiting = Instant::now();
    while !std::fs::read_to_string(&log)
        .unwrap_or_default()
        .contains("logs --follow")
    {
        assert!(
            waiting.elapsed() < Duration::from_secs(60),
            "the start never waited on the proxy"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let cancelled = Instant::now();
    handle.cancel();
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    let elapsed = cancelled.elapsed();

    assert_eq!(ended(&events), &StopCause::Cancelled, "{events:#?}");
    assert!(elapsed < Duration::from_secs(10), "took {elapsed:?}");
    let calls = std::fs::read_to_string(&log).expect("the stand-in ran");
    let (_, after) = calls
        .split_once("logs --follow")
        .expect("the start waited on the proxy");
    assert!(
        after.contains(&format!(
            "rm --force --ignore --time 0 --filter label=loom.run={id}"
        )),
        "the half-made start was not aborted: {calls}"
    );
    handle.join().await;
    world.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn credentials_pass_by_name_never_by_value() {
    let world = World::new().await;
    let secret = format!("s3cr3t-{}", RunId::new());
    let log: PathBuf = world.tmp.path().join("podman-calls.log");
    let wrapper = world.tmp.path().join("podman-wrapper");
    // The wrapper is Loom's environment: it holds the secret and logs every podman call.
    script(
        &wrapper,
        &format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\nLOOM_TEST_SECRET='{secret}' exec podman \"$@\"\n",
            log.display()
        ),
    );
    let mut config = world.config();
    config.podman = wrapper.display().to_string();
    config.credentials = vec!["LOOM_TEST_SECRET".to_owned()];
    let (_, events, _guard) = world.run(config.clone(), launcher(&config, "report")).await;

    assert_eq!(ended(&events), &StopCause::Completed, "{events:#?}");
    assert_eq!(report(&events)["env"]["LOOM_TEST_SECRET"], secret.as_str());
    let calls = std::fs::read_to_string(&log).expect("the wrapper ran");
    assert!(calls.contains("--env LOOM_TEST_SECRET "), "{calls}");
    assert!(
        !calls.contains("s3cr3t-"),
        "a value on a command line: {calls}"
    );
    for event in &events {
        let text = format!("{event:?}");
        if !text.contains("fake_report") {
            assert!(!text.contains("s3cr3t-"), "a value in an event: {text}");
        }
    }
    world.end().await;
}

// A start that fails (no such image) is the host's fault before the CLI began (spec P05 §11.6).
// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_start_leaves_nothing_behind() {
    let world = World::new().await;
    let mut config = world.config();
    config.image = "localhost/loom-test/no-such-image:missing".to_owned();
    let (id, events, _guard) = world.run(config.clone(), launcher(&config, "report")).await;

    assert!(
        matches!(
            ended(&events),
            StopCause::Loom { fault, worked: false } if fault.place == Place::Host
        ),
        "{events:#?}"
    );
    assert_nothing_left(id);
    world.end().await;
}

/// A stand-in `podman` that logs its calls, lists `left` as a network of the run that the
/// prune kept, and fails `network rm` when `rm_fails`. Returns its config and its log.
fn stand_in_teardown(
    tmp: &Path,
    left: &str,
    rm_fails: bool,
) -> (loom_run::config::RunConfig, PathBuf) {
    let log = tmp.join("calls.log");
    let stand_in = tmp.join("podman");
    let rm = if rm_fails {
        "echo in use >&2; exit 2"
    } else {
        ":"
    };
    script(
        &stand_in,
        &format!(
            "#!/bin/sh\nprintf '%s\n' \"$*\" >> '{}'\ncase \"$1 $2\" in\n\
             'network ls') echo '{left}' ;;\n'network rm') {rm} ;;\nesac\n",
            log.display()
        ),
    );
    let mut config = podman_config(&tmp.join("data"));
    config.podman = stand_in.display().to_string();
    (config, log)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_network_the_prune_keeps_is_removed_by_force() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let run = RunId::new();
    let left = format!("loom-run-{run}");
    let (config, log) = stand_in_teardown(tmp.path(), &left, false);

    let result = PodmanLauncher::new(&config).abort(run).await;

    assert!(result.is_ok(), "{result:?}");
    let calls = std::fs::read_to_string(&log).expect("the stand-in ran");
    let calls: Vec<&str> = calls.lines().collect();
    assert_eq!(
        calls.last(),
        Some(&format!("network rm --force {left}").as_str()),
        "{calls:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_network_that_stays_is_an_error() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let run = RunId::new();
    let (config, _log) = stand_in_teardown(tmp.path(), &format!("loom-run-{run}"), true);

    let result = PodmanLauncher::new(&config).abort(run).await;

    assert!(result.is_err(), "a network stayed and no error came");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sweep_removes_everything_of_every_run_by_the_label_key() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let left = format!("loom-run-{}", RunId::new());
    let (config, log) = stand_in_teardown(tmp.path(), &left, false);

    let result = PodmanLauncher::new(&config).sweep().await;

    assert!(result.is_ok(), "{result:?}");
    let calls = std::fs::read_to_string(&log).expect("the stand-in ran");
    let calls: Vec<&str> = calls.lines().collect();
    assert_eq!(
        calls,
        vec![
            "rm --force --ignore --time 0 --filter label=loom.run",
            "network prune --force --filter label=loom.run",
            "network ls --quiet --filter label=loom.run",
            &format!("network rm --force {left}"),
        ],
    );
}
