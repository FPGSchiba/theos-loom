//! Reading a capture folder as untrusted (spec §10.2, H3, H5): what a hostile capture can leave,
//! and what Loom makes of it.
// Test code throughout.
#![cfg(test)]

use std::path::Path;

use loom_core::run::RunId;
use loom_run::capture::manifest::{FORMAT, LogEntry, LogState, Manifest};
use loom_run::capture::{CaptureError, CaptureLimits, read};

const BASE: &str = "1111111111111111111111111111111111111111";

fn manifest(run: RunId) -> Manifest {
    Manifest {
        format: FORMAT,
        run,
        base: BASE.to_owned(),
        head: "2".repeat(40),
        snapshot: "3".repeat(40),
        logs: vec![
            LogEntry {
                name: "dispatches.jsonl".into(),
                state: LogState::Present,
            },
            LogEntry {
                name: "skills.jsonl".into(),
                state: LogState::Absent,
            },
        ],
    }
}

/// A capture folder as `loom kit capture` leaves it: a bundle, one log, the manifest.
fn folder(dir: &Path, run: RunId) {
    std::fs::create_dir_all(dir.join("logs")).expect("logs");
    std::fs::write(dir.join("run.bundle"), "# v2 git bundle\n").expect("bundle");
    std::fs::write(dir.join("logs/dispatches.jsonl"), "{\"n\":1}\n{\"n\":2}\n").expect("log");
    let text = serde_json::to_string(&manifest(run)).expect("json");
    std::fs::write(dir.join("capture.json"), text).expect("manifest");
}

fn limits() -> CaptureLimits {
    CaptureLimits {
        max_bundle_bytes: 1000,
        max_log_bytes: 100,
        ..CaptureLimits::default()
    }
}

fn invalid(result: Result<impl std::fmt::Debug, CaptureError>) -> String {
    match result {
        Err(CaptureError::Invalid(message)) => message,
        other => panic!("not invalid: {other:?}"),
    }
}

// AC: TU-05.1
#[test]
fn a_capture_folder_is_read_with_its_manifest_and_logs() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let run = RunId::new();
    folder(tmp.path(), run);

    let capture = read(tmp.path(), run, BASE, &limits()).expect("a capture");

    assert_eq!(capture.manifest, manifest(run));
    let lines: Vec<serde_json::Value> = capture.log("dispatches.jsonl", 100).expect("the log");
    assert_eq!(lines.len(), 2);
    assert!(
        capture
            .log_bytes("skills.jsonl", 100)
            .expect("missing")
            .is_empty(),
        "a missing log reads as empty"
    );
    let cut = capture.log_bytes("dispatches.jsonl", 5);
    assert!(invalid(cut).contains("longer than 5"));
}

// AC: TU-05.4
#[test]
fn a_missing_manifest_or_bundle_is_invalid() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let run = RunId::new();
    folder(tmp.path(), run);
    std::fs::remove_file(tmp.path().join("capture.json")).expect("remove");
    assert!(invalid(read(tmp.path(), run, BASE, &limits())).contains("capture.json is missing"));

    folder(tmp.path(), run);
    std::fs::remove_file(tmp.path().join("run.bundle")).expect("remove");
    assert!(invalid(read(tmp.path(), run, BASE, &limits())).contains("run.bundle is missing"));
}

// AC: TU-05.4
#[test]
fn a_manifest_of_another_run_or_base_is_invalid() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let run = RunId::new();
    folder(tmp.path(), run);
    let other = RunId::new();
    assert!(invalid(read(tmp.path(), other, BASE, &limits())).contains("names run"));
    let base = "4".repeat(40);
    assert!(invalid(read(tmp.path(), run, &base, &limits())).contains("base"));
    std::fs::write(tmp.path().join("capture.json"), "{not json").expect("write");
    assert!(invalid(read(tmp.path(), run, BASE, &limits())).contains("capture.json"));
}

// AC: TU-05.4
#[test]
fn a_folder_over_its_total_cap_is_refused_before_anything_is_read() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let run = RunId::new();
    folder(tmp.path(), run);
    // Garbage in the manifest: only the size check may have looked at the folder.
    std::fs::write(tmp.path().join("capture.json"), "{not json").expect("write");
    let big = std::fs::File::create(tmp.path().join("logs/extra")).expect("extra");
    big.set_len(limits().max_total_bytes() + 1).expect("grow");

    let message = invalid(read(tmp.path(), run, BASE, &limits()));

    assert!(message.contains("more than"), "{message}");
    assert!(message.contains("bytes"), "{message}");
}

// AC: TU-05.4
#[test]
fn a_bundle_over_its_cap_is_invalid() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let run = RunId::new();
    folder(tmp.path(), run);
    // Over the bundle's cap, still within the folder's (which allows for the logs).
    let bundle = std::fs::File::create(tmp.path().join("run.bundle")).expect("bundle");
    bundle
        .set_len(limits().max_bundle_bytes + 10)
        .expect("grow");

    let message = invalid(read(tmp.path(), run, BASE, &limits()));

    assert!(message.contains("run.bundle holds"), "{message}");
}

// AC: TU-05.4
#[cfg(unix)]
#[test]
fn a_linked_logs_folder_reads_nothing_of_the_host() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let host = tmp.path().join("host");
    std::fs::create_dir(&host).expect("host");
    std::fs::write(host.join("dispatches.jsonl"), "{\"secret\":1}\n").expect("secret");
    let dir = tmp.path().join("capture");
    let run = RunId::new();
    folder(&dir, run);
    std::fs::remove_dir_all(dir.join("logs")).expect("remove logs");
    std::os::unix::fs::symlink(&host, dir.join("logs")).expect("link logs");
    let capture = read(&dir, run, BASE, &limits()).expect("the capture itself is fine");

    let log = capture.log::<serde_json::Value>("dispatches.jsonl", 100);

    assert!(invalid(log).contains("link"));
}

// AC: TU-05.4
#[cfg(unix)]
#[test]
fn a_linked_manifest_is_invalid() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path().join("capture");
    let run = RunId::new();
    folder(&dir, run);
    let elsewhere = tmp.path().join("capture.json");
    std::fs::rename(dir.join("capture.json"), &elsewhere).expect("move");
    std::os::unix::fs::symlink(&elsewhere, dir.join("capture.json")).expect("link");

    assert!(invalid(read(&dir, run, BASE, &limits())).contains("link"));
}
