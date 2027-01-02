//! Whole runs through the local launcher and the fake CLI (TU-03.2, TU-03.4, TU-03.6).
// Test code throughout, helpers included, as in `support/mod.rs`.
#![cfg(test)]

#[path = "support/fake.rs"]
mod fake;
mod support;

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use loom_core::fault::{Fault, Place};
use loom_core::run::{CapKind, RawStreamStore, RunEvent, RunId, StopCause, StreamKind, TokenKind};
use loom_run::WorkerClone;
use loom_run::caps::Caps;
use loom_run::config::{KitRef, RunSpec};
use loom_run::launcher::{
    BoxFuture, Exec, LaunchContext, LaunchError, Launcher, LocalLauncher, Session,
};
use loom_run::prices::PriceBook;
use loom_run::runner::{PreludeLimits, Runner};
use loom_run::stream::parse_line;
use loom_store::PgRawStreamStore;
use loom_store::testing::TestDb;
use support::{config, git, make_repo, plugin_json, spec};

const MODEL: &str = "claude-haiku-5-5";
/// What the fixture's usage costs at these prices is within 5 % of its `total_cost_usd`.
const FAIR_PRICES: &str = r#"{"claude-haiku-5-5": {
    "input_cost_per_token": 1e-7, "output_cost_per_token": 5e-7,
    "cache_creation_input_token_cost": 1.25e-7, "cache_creation_input_token_cost_above_1hr": 2e-7,
    "cache_read_input_token_cost": 1e-8}}"#;
/// Ten times [`FAIR_PRICES`].
const HIGH_PRICES: &str = r#"{"claude-haiku-5-5": {
    "input_cost_per_token": 1e-6, "output_cost_per_token": 5e-6,
    "cache_creation_input_token_cost": 1.25e-6, "cache_creation_input_token_cost_above_1hr": 2e-6,
    "cache_read_input_token_cost": 1e-7}}"#;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/streams")
        .join(name)
}

fn book(json: &str) -> PriceBook {
    PriceBook::from_litellm(json, &BTreeMap::new()).expect("prices parse")
}

/// One test's world: a repository, a kit at `v1`, a data dir and a throwaway database.
struct World {
    tmp: tempfile::TempDir,
    db: TestDb,
    spec: RunSpec,
}

impl World {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let repo = tmp.path().join("repo");
        make_repo(&repo, &[("a.txt", "a")]);
        let kit = tmp.path().join("kit");
        let manifest = plugin_json("1.2.3");
        make_repo(
            &kit,
            &[
                ("VERSION", "1.2.3\n"),
                (".claude-plugin/plugin.json", manifest.as_str()),
            ],
        );
        git(&kit, &["tag", "v1"]);
        let kit = KitRef {
            repository: kit.display().to_string(),
            version: "v1".to_owned(),
        };
        let mut spec = spec(&repo, "story/ED-12", kit);
        spec.prompt = "Reply with hi.\nSecond line.".to_owned();
        let db = TestDb::create().await.expect("test database");
        Self { tmp, db, spec }
    }

    fn data_dir(&self) -> PathBuf {
        self.tmp.path().join("data")
    }

    fn store(&self) -> PgRawStreamStore {
        PgRawStreamStore::new(self.db.pool().clone())
    }

    /// Runs `spec` to its end; returns the run's id, every event and the cause `join` gives.
    async fn run(
        &self,
        launcher: LocalLauncher,
        spec: RunSpec,
        prices: Option<PriceBook>,
    ) -> (RunId, Vec<RunEvent>, StopCause) {
        let runner = Runner::new(config(&self.data_dir()), launcher, self.store(), prices);
        let (handle, mut rx) = runner.start(spec).expect("start");
        let id = handle.id;
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        (id, events, handle.join().await)
    }

    /// A launcher for the fake CLI; its coverage profile goes to this world's directory.
    fn fake(&self) -> LocalLauncher {
        let (name, value) = fake::profile(self.tmp.path());
        LocalLauncher::new(fake::fake_claude()).with_env(name, value)
    }

    /// A launcher for the fake CLI, replaying the fixture `stream`.
    fn replay(&self, stream: &str) -> LocalLauncher {
        self.fake()
            .with_env("FAKE_MODE", "replay")
            .with_env("FAKE_STREAM", fixture(stream).display().to_string())
    }

    async fn end(self) {
        self.db.drop_db().await.expect("drop the test database");
    }
}

fn ended(events: &[RunEvent]) -> &StopCause {
    match events.last() {
        Some(RunEvent::RunEnded { cause }) => cause,
        other => panic!("the last event is not RunEnded: {other:?}"),
    }
}

fn position(events: &[RunEvent], wanted: impl Fn(&RunEvent) -> bool) -> usize {
    events
        .iter()
        .position(wanted)
        .unwrap_or_else(|| panic!("event missing in {events:#?}"))
}

/// The events after the prelude (kit, image, update, version) and before the end.
fn stream_events(events: &[RunEvent]) -> &[RunEvent] {
    let start = position(events, |e| matches!(e, RunEvent::CliVersion { .. })) + 1;
    let end = events.len() - 1;
    &events[start..end]
}

fn with_caps(mut spec: RunSpec, caps: Caps) -> RunSpec {
    spec.caps = caps;
    spec
}

// AC: TU-03.2
#[tokio::test(flavor = "multi_thread")]
async fn a_replayed_run_yields_typed_events_and_its_raw_stream() {
    let world = World::new().await;
    let stderr = "warning: something on stderr\nsecond line\n";
    let launcher = world
        .replay("normal_run.jsonl")
        .with_env("FAKE_STDERR", stderr);

    let (id, events, cause) = world.run(launcher, world.spec.clone(), None).await;

    let bytes = std::fs::read(fixture("normal_run.jsonl")).expect("fixture");
    let expected: Vec<RunEvent> = bytes
        .split_inclusive(|b| *b == b'\n')
        .map(|line| parse_line(line.strip_suffix(b"\n").unwrap_or(line)))
        .collect();
    assert_eq!(stream_events(&events), expected.as_slice());
    assert_eq!(ended(&events), &StopCause::Completed);
    assert_eq!(cause, StopCause::Completed);
    let store = world.store();
    assert_eq!(
        store.read(id, StreamKind::Stdout).await.expect("stdout"),
        bytes
    );
    assert_eq!(
        store.read(id, StreamKind::Stderr).await.expect("stderr"),
        stderr.as_bytes()
    );
    assert!(
        !world.data_dir().join("runs").join(id.to_string()).exists(),
        "the run directory is removed"
    );
    world.end().await;
}

// AC: TU-03.2
// AC: TU-04.5
#[tokio::test(flavor = "multi_thread")]
async fn the_cli_is_updated_and_its_version_recorded() {
    let world = World::new().await;

    let (_, events, _) = world
        .run(
            world.replay("normal_run.jsonl"),
            world.spec.clone(),
            Some(book(FAIR_PRICES)),
        )
        .await;

    let kit = position(&events, |e| {
        matches!(e, RunEvent::Kit { version, kit_version, .. }
            if version == "v1" && kit_version == "1.2.3")
    });
    let version = position(
        &events,
        |e| matches!(e, RunEvent::CliVersion { version } if version == "9.9.9 (Fake)"),
    );
    let first = position(&events, |e| matches!(e, RunEvent::Init { .. }));
    assert!(kit < version && version < first, "{events:#?}");
    assert!(
        !events.iter().any(|e| matches!(
            e,
            RunEvent::CliUpdateFailed { .. } | RunEvent::SpendMismatch { .. }
        )),
        "{events:#?}"
    );
    assert_eq!(ended(&events), &StopCause::Completed);
    world.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_update_still_runs() {
    let world = World::new().await;
    let launcher = world
        .replay("normal_run.jsonl")
        .with_env("FAKE_UPDATE_FAILS", "1");

    let (_, events, _) = world.run(launcher, world.spec.clone(), None).await;

    let failed = position(&events, |e| matches!(e, RunEvent::CliUpdateFailed { .. }));
    let version = position(&events, |e| matches!(e, RunEvent::CliVersion { .. }));
    assert!(failed < version);
    assert_eq!(ended(&events), &StopCause::Completed);
    world.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prompt_goes_on_stdin() {
    let world = World::new().await;
    let launcher = world.fake().with_env("FAKE_MODE", "report");
    let mut spec = world.spec.clone();
    spec.model = Some("model-x".to_owned());
    spec.extra_args = vec!["--max-turns".to_owned(), "3".to_owned()];

    let (_, events, _) = world.run(launcher, spec.clone(), None).await;

    let report = events
        .iter()
        .find_map(|e| match e {
            RunEvent::Unknown { raw } if raw.contains("fake_report") => {
                Some(serde_json::from_str::<serde_json::Value>(raw).expect("report is JSON"))
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("no report in {events:#?}"));
    assert_eq!(report["stdin"], spec.prompt.as_str());
    let args: Vec<&str> = report["args"]
        .as_array()
        .expect("args")
        .iter()
        .filter_map(|a| a.as_str())
        .collect();
    assert_eq!(
        &args[..5],
        [
            "-p",
            "--output-format",
            "stream-json",
            "--verbose",
            "--dangerously-skip-permissions"
        ]
    );
    let plugin = args
        .iter()
        .position(|a| *a == "--plugin-dir")
        .expect("--plugin-dir");
    let kit_dir = Path::new(args[plugin + 1]);
    assert_eq!(
        // Trimmed: git may check the file out with CRLF on Windows.
        std::fs::read_to_string(kit_dir.join("VERSION"))
            .expect("the kit is there")
            .trim(),
        "1.2.3"
    );
    assert_eq!(report["kit_version"], "1.2.3");
    assert_eq!(report["branch"], "story/ED-12");
    assert_eq!(
        &args[plugin + 2..],
        ["--model", "model-x", "--max-turns", "3"]
    );
    assert!(!args.iter().any(|a| a.contains("Reply with hi")));
    assert_eq!(ended(&events), &StopCause::Completed);
    world.end().await;
}

// AC: TU-03.4
#[tokio::test(flavor = "multi_thread")]
async fn a_token_cap_stops_the_run_with_its_cause() {
    let world = World::new().await;
    let launcher = world
        .replay("normal_run.jsonl")
        .with_env("FAKE_THEN", "sleep");
    let caps = Caps {
        cache_read_tokens: Some(17_000),
        ..Caps::default()
    };

    let (_, events, cause) = world
        .run(launcher, with_caps(world.spec.clone(), caps), None)
        .await;

    let want = StopCause::Cap(CapKind::Tokens(TokenKind::CacheRead));
    assert_eq!(ended(&events), &want);
    assert_eq!(cause, want);
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, RunEvent::RunEnded { .. }))
            .count(),
        1
    );
    assert!(
        matches!(events[events.len() - 2], RunEvent::Assistant { .. }),
        "the event that crossed the cap is the last before the end: {events:#?}"
    );
    world.end().await;
}

// AC: TU-03.4
#[tokio::test(flavor = "multi_thread")]
async fn a_spend_cap_stops_the_run() {
    let world = World::new().await;
    let launcher = world
        .replay("normal_run.jsonl")
        .with_env("FAKE_THEN", "sleep");
    let caps = Caps {
        spend_usd: Some(0.001),
        ..Caps::default()
    };

    let (_, events, _) = world
        .run(
            launcher,
            with_caps(world.spec.clone(), caps),
            Some(book(FAIR_PRICES)),
        )
        .await;

    assert_eq!(ended(&events), &StopCause::Cap(CapKind::Spend));
    world.end().await;
}

// AC: TU-03.4
#[tokio::test(flavor = "multi_thread")]
async fn a_model_without_a_price_stops_a_run_with_a_spend_cap() {
    let world = World::new().await;
    let launcher = world
        .replay("normal_run.jsonl")
        .with_env("FAKE_THEN", "sleep");
    let caps = Caps {
        spend_usd: Some(100.0),
        ..Caps::default()
    };
    let other_models = book(r#"{"model-a": {"input_cost_per_token": 1e-6}}"#);

    let (_, events, _) = world
        .run(
            launcher,
            with_caps(world.spec.clone(), caps),
            Some(other_models),
        )
        .await;

    assert_eq!(
        ended(&events),
        &StopCause::NoPrice {
            model: MODEL.to_owned()
        }
    );
    world.end().await;
}

// AC: TU-03.4
#[tokio::test(flavor = "multi_thread")]
async fn a_silent_run_stops_at_its_time_cap() {
    let world = World::new().await;
    let launcher = world.fake().with_env("FAKE_MODE", "sleep");
    let caps = Caps {
        wall_time: Some(Duration::from_secs(2)),
        ..Caps::default()
    };
    let runner = Runner::new(config(&world.data_dir()), launcher, world.store(), None);
    let (handle, mut rx) = runner
        .start(with_caps(world.spec.clone(), caps))
        .expect("start");

    let mut started = None;
    let mut last = None;
    while let Some(event) = rx.recv().await {
        if matches!(event, RunEvent::CliVersion { .. }) {
            started = Some(Instant::now());
        }
        last = Some(event);
    }
    let started = started.expect("the CLI version is recorded");

    assert!(
        started.elapsed() < Duration::from_secs(4),
        "stopped after {:?}",
        started.elapsed()
    );
    assert_eq!(
        last,
        Some(RunEvent::RunEnded {
            cause: StopCause::Cap(CapKind::WallTime)
        })
    );
    assert_eq!(handle.join().await, StopCause::Cap(CapKind::WallTime));
    world.end().await;
}

// AC: TU-03.6
#[tokio::test(flavor = "multi_thread")]
async fn a_rate_limit_ends_the_run_as_rate_limited() {
    let world = World::new().await;
    let launcher = world
        .replay("rate_limit_rejected.jsonl")
        .with_env("FAKE_THEN", "sleep");
    let begun = Instant::now();

    let (_, events, cause) = world.run(launcher, world.spec.clone(), None).await;

    let want = StopCause::RateLimited {
        resets_at: Some(1_795_891_800),
    };
    assert_eq!(ended(&events), &want);
    assert_eq!(cause, want);
    assert!(
        matches!(events[events.len() - 2], RunEvent::RateLimited { .. }),
        "{events:#?}"
    );
    assert!(
        begun.elapsed() < Duration::from_secs(30),
        "at once, not after the CLI's sleep"
    );
    world.end().await;
}

// AC: TU-03.6
#[tokio::test(flavor = "multi_thread")]
async fn a_429_result_ends_the_run_as_rate_limited() {
    let world = World::new().await;
    let launcher = world.replay("result_429.jsonl").with_env("FAKE_EXIT", "1");

    let (_, events, _) = world.run(launcher, world.spec.clone(), None).await;

    assert!(
        matches!(ended(&events), StopCause::RateLimited { .. }),
        "{events:#?}"
    );
    world.end().await;
}

// AC: TU-03.6
#[tokio::test(flavor = "multi_thread")]
async fn an_auth_failure_ends_the_run_as_auth_failed() {
    let world = World::new().await;
    let launcher = world
        .replay("auth_failure.jsonl")
        .with_env("FAKE_EXIT", "1");

    let (_, events, cause) = world.run(launcher, world.spec.clone(), None).await;

    assert_eq!(ended(&events), &StopCause::AuthFailed);
    assert_eq!(cause, StopCause::AuthFailed);
    assert!(
        matches!(events[events.len() - 2], RunEvent::AuthFailed { .. }),
        "{events:#?}"
    );
    world.end().await;
}

// AC: TU-03.6
#[tokio::test(flavor = "multi_thread")]
async fn an_auth_failure_ends_the_run_at_the_first_retry() {
    let world = World::new().await;
    // Lines 4 seconds apart: the first retry comes at 4 s, the CLI's own answer at 12 s.
    let launcher = world
        .replay("auth_failure.jsonl")
        .with_env("FAKE_DELAY_MS", "4000");
    let begun = Instant::now();

    let (_, events, cause) = world.run(launcher, world.spec.clone(), None).await;

    assert_eq!(cause, StopCause::AuthFailed);
    assert!(
        matches!(&events[events.len() - 2], RunEvent::AuthFailed { message } if message.contains("401")),
        "{events:#?}"
    );
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, RunEvent::Assistant { .. } | RunEvent::Result { .. })),
        "the run went on past the retry: {events:#?}"
    );
    assert!(
        begun.elapsed() < Duration::from_secs(10),
        "at the retry, not after the CLI's answer"
    );
    world.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failing_cli_ends_as_failed() {
    let world = World::new().await;
    let launcher = world.replay("normal_run.jsonl").with_env("FAKE_EXIT", "3");

    let (_, events, _) = world.run(launcher, world.spec.clone(), None).await;

    assert_eq!(ended(&events), &StopCause::Failed { exit_code: Some(3) });
    world.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_run_ends_as_cancelled() {
    let world = World::new().await;
    let launcher = world.fake().with_env("FAKE_MODE", "sleep");
    let runner = Runner::new(config(&world.data_dir()), launcher, world.store(), None);
    let (handle, mut rx) = runner.start(world.spec.clone()).expect("start");
    let id = handle.id;

    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        let init = matches!(event, RunEvent::Init { .. });
        events.push(event);
        if init {
            handle.cancel();
        }
    }

    assert_eq!(ended(&events), &StopCause::Cancelled);
    let end = handle.ended().await;
    assert_eq!(end.cause, StopCause::Cancelled);
    assert!(end.stopped && !end.worked, "no message had come: {end:?}");
    assert!(!world.data_dir().join("runs").join(id.to_string()).exists());
    world.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_cancelled_before_it_starts_cleans_up() {
    let world = World::new().await;
    let launcher = world.replay("normal_run.jsonl");
    let runner = Runner::new(config(&world.data_dir()), launcher, world.store(), None);
    let (handle, mut rx) = runner.start(world.spec.clone()).expect("start");
    let id = handle.id;
    handle.cancel();

    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }

    assert_eq!(ended(&events), &StopCause::Cancelled);
    assert!(!world.data_dir().join("runs").join(id.to_string()).exists());
    world.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_spend_mismatch_is_recorded() {
    let world = World::new().await;

    let (_, events, _) = world
        .run(
            world.replay("normal_run.jsonl"),
            world.spec.clone(),
            Some(book(HIGH_PRICES)),
        )
        .await;

    let mismatch = events
        .iter()
        .find_map(|e| match e {
            RunEvent::SpendMismatch {
                computed_usd,
                reported_usd,
            } => Some((*computed_usd, *reported_usd)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no mismatch in {events:#?}"));
    assert!((mismatch.1 - 0.004_479_76).abs() < 1e-12, "{mismatch:?}");
    assert!(mismatch.0 > 0.04, "{mismatch:?}");
    assert!(matches!(
        events[events.len() - 2],
        RunEvent::SpendMismatch { .. }
    ));
    assert_eq!(ended(&events), &StopCause::Completed);
    world.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kept_run_dir_stays() {
    let world = World::new().await;
    let mut config = config(&world.data_dir());
    config.keep_run_dirs = true;
    let runner = Runner::new(
        config,
        world.replay("normal_run.jsonl"),
        world.store(),
        None,
    );
    let (handle, mut rx) = runner.start(world.spec.clone()).expect("start");
    while rx.recv().await.is_some() {}
    let id = handle.id;

    assert_eq!(handle.join().await, StopCause::Completed);
    assert!(
        world
            .data_dir()
            .join("runs")
            .join(id.to_string())
            .join("work")
            .is_dir()
    );
    world.end().await;
}

/// A launcher whose start never finishes (or fails at once), and which records `abort`.
#[derive(Clone, Default)]
struct StuckLauncher {
    fails: bool,
    /// What a failing start returns instead of a plain error.
    fault: Option<Fault>,
    entered: Arc<tokio::sync::Notify>,
    aborted: Arc<AtomicBool>,
}

impl Launcher for StuckLauncher {
    fn start(
        &self,
        _ctx: LaunchContext,
    ) -> impl Future<Output = Result<Box<dyn Session>, LaunchError>> + Send {
        let this = self.clone();
        async move {
            this.entered.notify_one();
            if !this.fails {
                tokio::time::sleep(Duration::from_secs(3600)).await;
            }
            Err(this.fault.map_or_else(
                || LaunchError::Other("the start failed".to_owned()),
                LaunchError::Fault,
            ))
        }
    }

    fn abort(&self, _run: RunId) -> impl Future<Output = Result<(), LaunchError>> + Send {
        self.aborted.store(true, Ordering::SeqCst);
        std::future::ready(Ok(()))
    }
}

async fn run_stuck(world: &World, launcher: StuckLauncher, cancel: bool) -> (RunId, Vec<RunEvent>) {
    let runner = Runner::new(
        config(&world.data_dir()),
        launcher.clone(),
        world.store(),
        None,
    );
    let (handle, mut rx) = runner.start(world.spec.clone()).expect("start");
    let id = handle.id;
    launcher.entered.notified().await;
    if cancel {
        handle.cancel();
    }
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }
    handle.join().await;
    (id, events)
}

fn ends(events: &[RunEvent]) -> usize {
    events
        .iter()
        .filter(|e| matches!(e, RunEvent::RunEnded { .. }))
        .count()
}

// The container launcher relies on this to leave nothing of a cancelled start (TU-03.3).
#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_during_the_start_aborts_it() {
    let world = World::new().await;
    let launcher = StuckLauncher::default();

    let (id, events) = run_stuck(&world, launcher.clone(), true).await;

    assert_eq!(ended(&events), &StopCause::Cancelled);
    assert_eq!(ends(&events), 1);
    assert!(launcher.aborted.load(Ordering::SeqCst), "abort was called");
    assert!(!world.data_dir().join("runs").join(id.to_string()).exists());
    world.end().await;
}

// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_start_is_aborted_and_is_the_host_fault() {
    let world = World::new().await;
    let launcher = StuckLauncher {
        fails: true,
        ..StuckLauncher::default()
    };

    let (_, events) = run_stuck(&world, launcher.clone(), false).await;

    let cause = ended(&events);
    let StopCause::Loom { fault, worked } = cause else {
        panic!("not a fault of Loom: {cause:?}");
    };
    assert_eq!(fault.place, Place::Host);
    assert!(fault.what.contains("the start failed"), "{fault}");
    assert!(!worked);
    assert_eq!(ends(&events), 1);
    assert!(launcher.aborted.load(Ordering::SeqCst), "abort was called");
    world.end().await;
}

// A fault the launcher's caller has placed passes through the runner as it is.
// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_fault_a_launcher_names_is_passed_on_unchanged() {
    let world = World::new().await;
    let named = Fault::new(Place::Decider, "the decider is away");
    let launcher = StuckLauncher {
        fails: true,
        fault: Some(named.clone()),
        ..StuckLauncher::default()
    };

    let (_, events) = run_stuck(&world, launcher, false).await;

    assert_eq!(
        ended(&events),
        &StopCause::Loom {
            fault: named,
            worked: false
        }
    );
    world.end().await;
}

// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_run_that_never_launched_is_not_aborted_and_is_its_repository_fault() {
    let world = World::new().await;
    let launcher = StuckLauncher::default();
    // A run whose clone fails never reaches the launcher: nothing to abort.
    let mut spec = world.spec.clone();
    spec.repo_url = world.tmp.path().join("missing").display().to_string();
    let runner = Runner::new(
        config(&world.data_dir()),
        launcher.clone(),
        world.store(),
        None,
    );
    let (handle, mut rx) = runner.start(spec).expect("start");
    while rx.recv().await.is_some() {}

    let cause = handle.join().await;
    let StopCause::Loom { fault, worked } = &cause else {
        panic!("not a fault of Loom: {cause:?}");
    };
    assert_eq!(
        fault.place,
        Place::Repository {
            repo: "o/n".to_owned()
        }
    );
    assert!(!worked);
    assert!(!launcher.aborted.load(Ordering::SeqCst));
    world.end().await;
}

/// The limit a test makes a hanging command run into.
const SHORT: Duration = Duration::from_millis(500);
/// The limit of the command a test does not hang: long enough for a slow machine (an
/// instrumented build under full load once took over 500 ms for `claude --version`).
const ROOMY: Duration = Duration::from_secs(30);

#[tokio::test(flavor = "multi_thread")]
async fn a_hung_update_is_given_up_and_the_run_goes_on() {
    let world = World::new().await;
    let launcher = world
        .replay("normal_run.jsonl")
        .with_env("FAKE_UPDATE_HANGS", "1");
    let runner = Runner::new(config(&world.data_dir()), launcher, world.store(), None)
        .with_prelude_limits(PreludeLimits {
            update: SHORT,
            version: ROOMY,
        });
    let (handle, mut rx) = runner.start(world.spec.clone()).expect("start");
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }

    let failed = position(
        &events,
        |e| matches!(e, RunEvent::CliUpdateFailed { message } if message.contains("did not end")),
    );
    let version = position(&events, |e| matches!(e, RunEvent::CliVersion { .. }));
    assert!(failed < version);
    assert_eq!(ended(&events), &StopCause::Completed);
    assert_eq!(handle.join().await, StopCause::Completed);
    world.end().await;
}

// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_hung_version_is_the_host_fault() {
    let world = World::new().await;
    let launcher = world
        .replay("normal_run.jsonl")
        .with_env("FAKE_VERSION_HANGS", "1");
    let runner = Runner::new(config(&world.data_dir()), launcher, world.store(), None)
        .with_prelude_limits(PreludeLimits {
            update: ROOMY,
            version: SHORT,
        });
    let (handle, mut rx) = runner.start(world.spec.clone()).expect("start");
    let mut events = Vec::new();
    while let Some(event) = rx.recv().await {
        events.push(event);
    }

    assert!(
        !events
            .iter()
            .any(|e| matches!(e, RunEvent::CliVersion { .. }))
    );
    let cause = handle.join().await;
    assert_eq!(ended(&events), &cause);
    let StopCause::Loom { fault, worked } = &cause else {
        panic!("not a fault of Loom: {cause:?}");
    };
    assert_eq!(fault.place, Place::Host);
    assert!(fault.what.contains("--version"), "{fault}");
    assert!(!worked);
    world.end().await;
}

// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_version_that_fails_is_the_host_fault_and_names_its_code() {
    let world = World::new().await;
    let launcher = world
        .replay("normal_run.jsonl")
        .with_env("FAKE_VERSION_FAILS", "1");

    let (_, events, cause) = world.run(launcher, world.spec.clone(), None).await;

    assert_eq!(ended(&events), &cause);
    let StopCause::Loom { fault, worked } = &cause else {
        panic!("not a fault of Loom: {cause:?}");
    };
    assert_eq!(fault.place, Place::Host);
    assert!(
        fault.what.contains("--version") && fault.what.contains('3'),
        "{fault}"
    );
    assert!(!worked);
    world.end().await;
}

// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn an_exec_that_cannot_start_is_the_host_fault_and_names_the_program() {
    let world = World::new().await;
    let launcher = LocalLauncher::new(world.tmp.path().join("no-such-claude"));

    let (_, events, cause) = world.run(launcher, world.spec.clone(), None).await;

    assert_eq!(ended(&events), &cause);
    let StopCause::Loom { fault, worked } = &cause else {
        panic!("not a fault of Loom: {cause:?}");
    };
    assert_eq!(fault.place, Place::Host);
    assert!(fault.what.contains("no-such-claude"), "{fault}");
    assert!(!worked);
    world.end().await;
}

/// A launcher whose `-p` command is lost after it wrote its stream, as when Podman loses a
/// container: the wait for its end fails.
struct LosingLauncher(LocalLauncher);

struct LosingSession(Box<dyn Session>);

impl Launcher for LosingLauncher {
    fn start(
        &self,
        ctx: LaunchContext,
    ) -> impl Future<Output = Result<Box<dyn Session>, LaunchError>> + Send {
        let start = self.0.start(ctx);
        async move {
            let session: Box<dyn Session> = Box::new(LosingSession(start.await?));
            Ok(session)
        }
    }

    fn abort(&self, run: RunId) -> impl Future<Output = Result<(), LaunchError>> + Send {
        self.0.abort(run)
    }
}

impl Session for LosingSession {
    fn exec<'a>(
        &'a mut self,
        args: &'a [String],
        stdin: Option<String>,
    ) -> BoxFuture<'a, Result<Exec, LaunchError>> {
        Box::pin(async move {
            let mut exec = self.0.exec(args, stdin).await?;
            if args.iter().any(|a| a == "-p") {
                let real = exec.exit;
                exec.exit = Box::pin(async move {
                    real.await?;
                    // After the reader has taken the stream: the loss comes late.
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    Err(LaunchError::Other("the container is lost".to_owned()))
                });
            }
            Ok(exec)
        })
    }

    fn stop(&mut self) -> BoxFuture<'_, Result<(), LaunchError>> {
        self.0.stop()
    }

    fn worker_clone(&self) -> &WorkerClone {
        self.0.worker_clone()
    }

    fn image_id(&self) -> Option<String> {
        self.0.image_id()
    }

    fn kit_dir(&self) -> String {
        self.0.kit_dir()
    }
}

// After the CLI has begun to work a lost container is still Loom's, and `worked` says so.
// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_container_after_the_first_message_is_the_host_fault_with_the_work_done() {
    let world = World::new().await;
    let launcher = LosingLauncher(world.replay("normal_run.jsonl"));
    let runner = Runner::new(config(&world.data_dir()), launcher, world.store(), None);
    let (handle, mut rx) = runner.start(world.spec.clone()).expect("start");
    while rx.recv().await.is_some() {}

    let cause = handle.join().await;
    let StopCause::Loom { fault, worked } = &cause else {
        panic!("not a fault of Loom: {cause:?}");
    };
    assert_eq!(fault.place, Place::Host);
    assert!(fault.what.contains("the container is lost"), "{fault}");
    assert!(worked);
    world.end().await;
}

// Whatever ends a run, the runner says whether its worker had begun: a cancel after the first message
// stopped paid work.
// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_run_cancelled_after_its_first_message_had_begun_to_work() {
    let world = World::new().await;
    let launcher = world
        .replay("normal_run.jsonl")
        .with_env("FAKE_THEN", "sleep");
    let runner = Runner::new(config(&world.data_dir()), launcher, world.store(), None);
    let (handle, mut rx) = runner.start(world.spec.clone()).expect("start");
    while let Some(event) = rx.recv().await {
        if matches!(event, RunEvent::Assistant { .. }) {
            handle.cancel();
        }
    }

    let end = handle.ended().await;

    assert_eq!(end.cause, StopCause::Cancelled);
    assert!(end.worked, "{end:?}");
    world.end().await;
}

/// Line `n` (from 0) of a stream fixture.
fn fixture_line(name: &str, n: usize) -> String {
    std::fs::read_to_string(fixture(name))
        .expect("the fixture")
        .lines()
        .nth(n)
        .expect("the line")
        .to_owned()
}

impl World {
    /// A launcher for the fake CLI, replaying `lines`.
    fn replay_lines(&self, lines: &[String]) -> LocalLauncher {
        let file = self.tmp.path().join("stream.jsonl");
        std::fs::write(&file, lines.join("\n") + "\n").expect("write the stream");
        self.fake()
            .with_env("FAKE_MODE", "replay")
            .with_env("FAKE_STREAM", file.display().to_string())
    }
}

/// What a run of the fake CLI ended with, for one row of the outage table.
async fn cause_of(
    launcher: impl Fn(&World) -> LocalLauncher,
    caps: Caps,
    prices: bool,
) -> StopCause {
    let world = World::new().await;
    let prices = prices.then(|| book(FAIR_PRICES));
    let (_, events, cause) = world
        .run(
            launcher(&world),
            with_caps(world.spec.clone(), caps),
            prices,
        )
        .await;
    assert_eq!(ended(&events), &cause);
    world.end().await;
    cause
}

fn claude_outage(worked: bool) -> impl Fn(&StopCause) -> bool {
    move |cause| {
        matches!(
            cause,
            StopCause::Loom { fault, worked: w }
                if fault.place == Place::Claude && *w == worked
        )
    }
}

// How the worker's end is told (spec P05 §11.6): an outage is Loom's, anything after a real
// message is the worker's.
// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn an_outage_is_told_apart_from_the_worker_s_failure() {
    let retry = fixture_line("outage_529.jsonl", 1);
    let real = fixture_line("normal_run.jsonl", 1);

    let cause = cause_of(
        |w| w.replay("outage_529.jsonl").with_env("FAKE_EXIT", "1"),
        Caps::default(),
        false,
    )
    .await;
    assert!(claude_outage(false)(&cause), "outage_529: {cause:?}");

    let cause = cause_of(
        |w| {
            w.replay("outage_no_response.jsonl")
                .with_env("FAKE_EXIT", "1")
        },
        Caps::default(),
        false,
    )
    .await;
    assert!(claude_outage(true)(&cause), "outage_no_response: {cause:?}");

    // A real message after the retry: the CLI went on, so what follows is the worker's.
    let cause = cause_of(
        |w| {
            w.replay_lines(&[retry.clone(), real.clone()])
                .with_env("FAKE_EXIT", "1")
        },
        Caps::default(),
        false,
    )
    .await;
    assert_eq!(cause, StopCause::Failed { exit_code: Some(1) });

    let cause = cause_of(
        |w| w.replay("invalid_request.jsonl").with_env("FAKE_EXIT", "1"),
        Caps::default(),
        false,
    )
    .await;
    assert_eq!(cause, StopCause::Failed { exit_code: Some(1) });

    // The wall-time cap while the last answer was an outage.
    let caps = Caps {
        wall_time: Some(Duration::from_secs(2)),
        ..Caps::default()
    };
    let cause = cause_of(
        |w| {
            w.replay_lines(std::slice::from_ref(&retry))
                .with_env("FAKE_THEN", "sleep")
        },
        caps,
        false,
    )
    .await;
    assert!(claude_outage(false)(&cause), "wall time: {cause:?}");

    // The spend cap is the worker's: it spent too much.
    let caps = Caps {
        spend_usd: Some(0.001),
        ..Caps::default()
    };
    let cause = cause_of(
        |w| {
            w.replay_lines(&[retry.clone(), real.clone()])
                .with_env("FAKE_THEN", "sleep")
        },
        caps,
        true,
    )
    .await;
    assert_eq!(cause, StopCause::Cap(CapKind::Spend));
}

// The rate limit and the sign-in keep their causes when an outage came first.
// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_in_failure_after_an_outage_stays_a_sign_in_failure() {
    let lines = [
        fixture_line("outage_529.jsonl", 1),
        fixture_line("auth_failure.jsonl", 1),
    ];
    let cause = cause_of(
        |w| w.replay_lines(&lines).with_env("FAKE_EXIT", "1"),
        Caps::default(),
        false,
    )
    .await;
    assert_eq!(cause, StopCause::AuthFailed);
}

// The CLI's own `<synthetic>` message has no price: with a spend cap and prices it must not end
// the run as `NoPrice`, and it must not hide the sign-in failure either.
// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn the_cli_s_own_message_is_not_priced_under_a_spend_cap() {
    let caps = Caps {
        spend_usd: Some(100.0),
        ..Caps::default()
    };
    let cause = cause_of(
        |w| w.replay("outage_529.jsonl").with_env("FAKE_EXIT", "1"),
        caps,
        true,
    )
    .await;
    assert!(claude_outage(false)(&cause), "outage_529: {cause:?}");
    let cause = cause_of(
        |w| w.replay("auth_failure.jsonl").with_env("FAKE_EXIT", "1"),
        caps,
        true,
    )
    .await;
    assert_eq!(cause, StopCause::AuthFailed);
}

// Before the CLI starts everything is Loom's, also when the wall-time cap runs out in the prelude.
// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_cap_that_runs_out_before_the_cli_starts_is_the_host_fault() {
    let world = World::new().await;
    let launcher = world
        .replay("normal_run.jsonl")
        .with_env("FAKE_VERSION_HANGS", "1");
    let caps = Caps {
        wall_time: Some(Duration::from_secs(1)),
        ..Caps::default()
    };
    let runner = Runner::new(config(&world.data_dir()), launcher, world.store(), None)
        .with_prelude_limits(PreludeLimits {
            update: ROOMY,
            version: ROOMY,
        });
    let (handle, mut rx) = runner
        .start(with_caps(world.spec.clone(), caps))
        .expect("start");
    while rx.recv().await.is_some() {}

    let cause = handle.join().await;
    let StopCause::Loom { fault, worked } = &cause else {
        panic!("not a fault of Loom: {cause:?}");
    };
    assert_eq!(fault.place, Place::Host);
    assert!(fault.what.contains("did not start in time"), "{fault}");
    assert!(!worked);
    world.end().await;
}

// The kit's fault is told at the kit's slug, never its URL.
// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_kit_that_cannot_be_fetched_is_its_repository_fault_at_its_slug() {
    let world = World::new().await;
    let mut spec = world.spec.clone();
    spec.kit.version = "no-such-tag".to_owned();
    spec.kit_slug = "k/the-kit".to_owned();

    let (_, events, cause) = world.run(world.fake(), spec, None).await;

    assert_eq!(ended(&events), &cause);
    let StopCause::Loom { fault, worked } = &cause else {
        panic!("not a fault of Loom: {cause:?}");
    };
    assert_eq!(
        fault.place,
        Place::Repository {
            repo: "k/the-kit".to_owned()
        }
    );
    assert!(!worked);
    world.end().await;
}

struct PanickingLauncher;

impl Launcher for PanickingLauncher {
    async fn start(&self, _ctx: LaunchContext) -> Result<Box<dyn Session>, LaunchError> {
        tokio::task::yield_now().await;
        panic!("the launcher panics")
    }

    fn abort(&self, _run: RunId) -> impl Future<Output = Result<(), LaunchError>> + Send {
        std::future::ready(Ok(()))
    }
}

// A run task of Loom's that panics is Loom's fault; whether the worker had begun is unknown, so it
// counts as if it had (decision D-h).
// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_run_task_that_panics_is_the_host_fault_with_the_work_unknown() {
    let world = World::new().await;
    let runner = Runner::new(
        config(&world.data_dir()),
        PanickingLauncher,
        world.store(),
        None,
    );
    let (handle, mut rx) = runner.start(world.spec.clone()).expect("start");
    while rx.recv().await.is_some() {}

    let cause = handle.join().await;

    let StopCause::Loom { fault, worked } = &cause else {
        panic!("not a fault of Loom: {cause:?}");
    };
    assert_eq!(fault.place, Place::Host);
    assert!(*worked);
    world.end().await;
}
