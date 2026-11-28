//! One whole run in a rootless Podman container, end to end (TU-03): the Podman launcher with
//! the run's proxy, the fake CLI replaying a recorded stream, the typed events, the raw stream
//! in PostgreSQL, the end and the clean-up. Linux only (D2): on other systems this file compiles
//! to nothing.
#![cfg(target_os = "linux")]
// Test code throughout, helpers included, as in `support/mod.rs`.
#![cfg(test)]

#[path = "support/fake.rs"]
mod fake;
#[path = "support/podman.rs"]
mod podman;
mod support;
#[path = "support/world.rs"]
mod world;

use std::path::{Path, PathBuf};

use loom_core::run::{RawStreamStore, RunEvent, StopCause, StreamKind};
use loom_run::stream::parse_line;
use loom_store::PgRawStreamStore;
use podman::{assert_nothing_left, launcher, podman};
use world::{World, ended};

/// Where the recorded stream is mounted in the container.
const STREAM_IN_CONTAINER: &str = "/fixtures/stream.jsonl";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/streams")
        .join(name)
}

/// The events after the prelude (kit, image, update, version) and before the end.
fn stream_events(events: &[RunEvent]) -> &[RunEvent] {
    let start = events
        .iter()
        .position(|e| matches!(e, RunEvent::CliVersion { .. }))
        .unwrap_or_else(|| panic!("no CliVersion in {events:#?}"))
        + 1;
    &events[start..events.len() - 1]
}

// AC: TU-03.1, TU-03.2, TU-03.5
#[tokio::test(flavor = "multi_thread")]
async fn a_full_run_in_a_container_streams_stores_and_ends() {
    let world = World::new().await;
    let config = world.config();
    let stream = fixture("normal_run.jsonl");
    let launcher = launcher(&config, "replay")
        .with_volume(format!("{}:{STREAM_IN_CONTAINER}:ro", stream.display()))
        .with_env("FAKE_STREAM", STREAM_IN_CONTAINER);

    let (id, events, _guard) = world.run(config.clone(), launcher).await;

    let bytes = std::fs::read(&stream).expect("fixture");
    let expected: Vec<RunEvent> = bytes
        .split_inclusive(|b| *b == b'\n')
        .map(|line| parse_line(line.strip_suffix(b"\n").unwrap_or(line)))
        .collect();
    // The proxy's `Egress` events may interleave; the fake replays offline and makes none.
    let streamed: Vec<RunEvent> = stream_events(&events)
        .iter()
        .filter(|e| !matches!(e, RunEvent::Egress { .. }))
        .cloned()
        .collect();
    assert_eq!(streamed, expected);
    let image = events.iter().find_map(|e| match e {
        RunEvent::Image { id } => Some(id.as_str()),
        _ => None,
    });
    let configured = podman(&["image", "inspect", "--format", "{{.Id}}", &config.image])
        .expect("podman image inspect runs");
    assert_eq!(image, Some(configured.as_str()), "the configured image ran");
    assert_eq!(ended(&events), &StopCause::Completed, "{events:#?}");
    let store = PgRawStreamStore::new(world.db.pool().clone());
    let stored = store.read(id, StreamKind::Stdout).await.expect("stdout");
    // As text, so a failure shows lines rather than bytes; then byte for byte.
    assert_eq!(
        String::from_utf8_lossy(&stored),
        String::from_utf8_lossy(&bytes)
    );
    assert_eq!(stored, bytes);
    assert!(
        !loom_run::workspace::run_dir(&config, id).exists(),
        "the run directory is removed"
    );
    assert_nothing_left(id);
    world.end().await;
}
