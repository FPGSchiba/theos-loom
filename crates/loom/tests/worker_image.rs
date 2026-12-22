//! The worker image (P05 R-t): built from `images/worker/Containerfile` with the `loom` of this
//! build, and every tool it promises answers `--version`. Linux with Podman (CI); the build
//! downloads the Claude CLI, `uv` and `rustup` (decision 0014).
#![cfg(target_os = "linux")]
// Test code throughout.
#![cfg(test)]

#[path = "support/worker_image.rs"]
mod worker_image;

use std::process::Command;

/// The tools of R-t, each asked for its version.
const TOOLS: [&str; 8] = ["git", "gh", "curl", "cc", "uv", "rustup", "claude", "loom"];

#[test]
fn the_worker_image_builds_and_every_tool_answers_version() {
    worker_image::build();
    for tool in TOOLS {
        let out = Command::new("podman")
            .args(["run", "--rm", worker_image::TAG, tool, "--version"])
            .output()
            .expect("podman runs");
        assert!(
            out.status.success(),
            "`{tool} --version` failed in the worker image: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert!(
            !out.stdout.is_empty() || !out.stderr.is_empty(),
            "`{tool} --version` printed nothing"
        );
    }
}
