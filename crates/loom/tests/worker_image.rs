//! The worker image (P05 R-t): built from `images/worker/Containerfile` with the `loom` of this
//! build, every tool it promises answers `--version`, and git asks gh for GitHub credentials
//! (H12). Linux with Podman (CI); the build downloads the Claude CLI, `uv` and `rustup`
//! (decision 0014).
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
    git_asks_gh_for_github_with_gh_token();
}

/// H12: in the image, git's credential helper for `https://github.com` is gh, which answers
/// from `GH_TOKEN`. Asked through `git credential fill`, git's own path to the helper on a push
/// over HTTPS (a push to a real GitHub server is the live test's).
fn git_asks_gh_for_github_with_gh_token() {
    let run = |script: &str| {
        let out = Command::new("podman")
            .args(["run", "--rm", "--env", "GH_TOKEN=test-token-h12"])
            .args([
                "--env",
                "GIT_TERMINAL_PROMPT=0",
                worker_image::TAG,
                "sh",
                "-c",
                script,
            ])
            .output()
            .expect("podman runs");
        assert!(
            out.status.success(),
            "`{script}` failed in the worker image: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let helper = run("git config --get-urlmatch credential.helper https://github.com");
    assert_eq!(helper.trim(), "!gh auth git-credential");
    let answer =
        run("printf 'protocol=https\nhost=github.com\npath=o/r.git\n\n' | git credential fill");
    assert!(
        answer.lines().any(|line| line == "password=test-token-h12"),
        "{answer}"
    );
}
