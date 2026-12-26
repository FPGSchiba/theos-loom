//! The capture image of the tests on CI (spec §10.8, R-ad): `buildpack-deps:trixie-scm` (Debian
//! with git), pinned by the digest of its multi-arch index (decision 0014), with this build's
//! `loom` mounted in. Linux only, like Podman.
//!
//! A binary includes this file with `#[path = "support/capture_image.rs"] mod capture_image;`
//! under `cfg(target_os = "linux")`; it uses all of it (see `common/mod.rs`).

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use loom_run::capture::PodmanCapturer;

/// The image, by digest.
pub const IMAGE: &str = "docker.io/library/buildpack-deps:trixie-scm@sha256:89616a31658cb4824ce7265ae639c9240d91662ac28a88538e644b5ae277e02f";
/// Where this build's `loom` is mounted; the image's `loom` is a wrapper that runs it.
pub const REAL_LOOM: &str = "/usr/local/bin/loom-build";

/// A Podman capturer of [`IMAGE`] whose `loom` first runs `before` (a shell line), then this
/// build's `loom`; the wrapper is written into `dir`. Pulls the image first.
pub fn capturer(dir: &Path, before: &str) -> PodmanCapturer {
    let pulled = Command::new("podman")
        .args(["pull", "--quiet", IMAGE])
        .output()
        .expect("podman runs");
    assert!(
        pulled.status.success(),
        "pull the capture image: {}",
        String::from_utf8_lossy(&pulled.stderr)
    );
    let wrapper = dir.join("loom-wrapper");
    std::fs::write(
        &wrapper,
        format!("#!/bin/sh\n{before}\nexec {REAL_LOOM} \"$@\"\n"),
    )
    .expect("write the wrapper");
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    PodmanCapturer::new("podman", IMAGE)
        .with_volume(format!("{}:{REAL_LOOM}:ro", env!("CARGO_BIN_EXE_loom")))
        .with_volume(format!("{}:/usr/local/bin/loom:ro", wrapper.display()))
}
