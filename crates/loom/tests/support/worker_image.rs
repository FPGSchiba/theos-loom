//! Builds the worker image (`images/worker/Containerfile`, P05 R-t) with the `loom` binary of this
//! build, for the image's container test and the live loop test. Linux only.
//!
//! Included with `#[path]` by the two binaries that use it, not by `support/mod.rs`: a binary
//! that does not use it would hold dead code.

use std::path::Path;
use std::process::Command;

/// The tag the tests give the image.
pub const TAG: &str = "localhost/loom-worker:test";

/// Builds the image from the Containerfile, with `loom` (the binary of this build) as the build
/// context's only file, and the host user's uid. Podman caches the layers; the installers of the
/// Claude CLI, `uv` and `rustup` need the network (decision 0014).
///
/// # Panics
/// When Podman does not run or the build fails; the message holds Podman's stderr.
pub fn build() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let containerfile = manifest.join("../../images/worker/Containerfile");
    let context = tempfile::tempdir().expect("a build context folder");
    std::fs::copy(env!("CARGO_BIN_EXE_loom"), context.path().join("loom")).expect("copy loom");
    let uid = Command::new("id").arg("-u").output().expect("id runs");
    let uid = String::from_utf8_lossy(&uid.stdout).trim().to_owned();
    let out = Command::new("podman")
        .args(["build", "--tag", TAG, "--build-arg"])
        .arg(format!("UID={uid}"))
        .arg("--file")
        .arg(&containerfile)
        .arg(context.path())
        .output()
        .expect("podman runs");
    assert!(
        out.status.success(),
        "podman build of the worker image failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}
