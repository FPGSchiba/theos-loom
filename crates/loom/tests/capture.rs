//! The capturers (spec §10.2, §10.8, H8): `loom kit capture` of this build, run on a worker's
//! clone by `LocalCapturer` as a process and, on Linux, by `PodmanCapturer` in a locked-down
//! container of the pinned `buildpack-deps:trixie-scm` image with this build's `loom` mounted
//! (R-ad; decision 0014).
// Test code throughout.
#![cfg(test)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use loom_core::run::RunId;
use loom_run::WorkerClone;
use loom_run::capture::{CaptureError, CaptureLimits, CaptureSpec, Capturer, LocalCapturer};
use loom_run::config::{KitRef, RunConfig, RunSpec};
use loom_run::workspace::Workspace;

/// Runs git in `dir` with a fixed identity; its trimmed stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// One test's world: a repository, a data dir, and a run's clone with one commit of the worker
/// on top of the base, plus an uncommitted file.
struct World {
    tmp: tempfile::TempDir,
    run: RunId,
    base: String,
    head: String,
    work: WorkerClone,
}

impl World {
    async fn new() -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).expect("repo");
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "a").expect("write");
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "initial"]);
        let config = RunConfig::from_toml(&format!(
            "data_dir = '{}'\nimage = 'img'\nproxy_image = 'proxy'\n",
            tmp.path().join("data").display()
        ))
        .expect("config");
        let spec = RunSpec {
            story_key: "ED-12".to_owned(),
            repo_url: repo.display().to_string(),
            story_branch: "story/ED-12".to_owned(),
            default_branch: "main".to_owned(),
            kit: KitRef {
                repository: repo.display().to_string(),
                version: "main".to_owned(),
            },
            prompt: "go".to_owned(),
            model: None,
            extra_args: Vec::new(),
            caps: loom_run::caps::Caps::default(),
            env: BTreeMap::new(),
            mounts: Vec::new(),
        };
        let run = RunId::new();
        let clone = Workspace::prepare(&config, run, &spec)
            .await
            .expect("the clone");
        // The setup before the start goes through the clone's own git.
        let base = clone.git(&["rev-parse", "HEAD"]).await.expect("the base");
        let path = clone.path().to_owned();
        std::fs::write(path.join("b.txt"), "b").expect("write");
        git(&path, &["add", "-A"]);
        git(&path, &["commit", "-q", "-m", "feat: b"]);
        std::fs::write(path.join("c.txt"), "uncommitted").expect("write");
        let head = git(&path, &["rev-parse", "HEAD"]);
        Self {
            run,
            base,
            head,
            work: clone.start(),
            tmp,
        }
    }

    fn out(&self) -> PathBuf {
        self.tmp
            .path()
            .join("data/captures")
            .join(self.run.to_string())
    }

    fn spec(&self, limits: CaptureLimits) -> CaptureSpec<'_> {
        CaptureSpec {
            run: self.run,
            work: &self.work,
            out: self.out(),
            base: self.base.clone(),
            branch: "story/ED-12".to_owned(),
            limits,
        }
    }
}

fn short(timeout: Duration) -> CaptureLimits {
    CaptureLimits {
        timeout,
        ..CaptureLimits::default()
    }
}

fn loom() -> LocalCapturer {
    LocalCapturer::new(env!("CARGO_BIN_EXE_loom"))
}

// AC: TU-05.1
#[tokio::test(flavor = "multi_thread")]
async fn the_local_capturer_runs_loom_kit_capture_on_the_clone() {
    let world = World::new().await;

    let capture = loom()
        .capture(&world.spec(short(Duration::from_secs(60))))
        .await
        .expect("the capture");

    assert_eq!(capture.dir, world.out());
    assert_eq!(capture.manifest.run, world.run);
    assert_eq!(capture.manifest.base, world.base);
    assert_eq!(capture.manifest.head, world.head);
    assert_ne!(capture.manifest.snapshot, world.head);
    assert!(capture.open("run.bundle").expect("open").is_some());
    let none: Vec<serde_json::Value> = capture.log("dispatches.jsonl", 1024).expect("a log");
    assert!(none.is_empty(), "a missing log reads as empty");
}

// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_capture_that_fails_says_why() {
    let world = World::new().await;
    let mut spec = world.spec(CaptureLimits::default());
    spec.branch = "story/other".to_owned();

    let error = loom().capture(&spec).await.expect_err("the wrong branch");

    match error {
        CaptureError::Failed { code, stderr } => {
            assert_eq!(code, Some(2));
            assert!(stderr.starts_with("loom: capture:"), "{stderr}");
        }
        other => panic!("not a failed command: {other}"),
    }
}

// AC: TU-05.4
#[tokio::test(flavor = "multi_thread")]
async fn a_capture_folder_that_exists_is_refused() {
    let world = World::new().await;
    std::fs::create_dir_all(world.out()).expect("a folder in the way");

    let error = loom()
        .capture(&world.spec(CaptureLimits::default()))
        .await
        .expect_err("not fresh");

    assert!(matches!(error, CaptureError::Io { .. }), "{error}");
}

// AC: TU-05.4
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_local_capture_past_its_timeout_is_killed() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new().await;
    let slow = world.tmp.path().join("slow-loom");
    std::fs::write(&slow, "#!/bin/sh\nexec sleep 600\n").expect("write");
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    let started = std::time::Instant::now();

    let error = LocalCapturer::new(&slow)
        .capture(&world.spec(short(Duration::from_secs(1))))
        .await
        .expect_err("a timeout");

    assert!(matches!(error, CaptureError::Timeout(_)), "{error}");
    assert!(started.elapsed() < Duration::from_secs(30));
}

// AC: TU-05.1
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_local_capture_gets_no_environment_beyond_what_git_needs() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new().await;
    let seen = world.tmp.path().join("env.txt");
    let stand_in = world.tmp.path().join("env-loom");
    std::fs::write(
        &stand_in,
        format!(
            "#!/bin/sh
env > '{}'
exit 3
",
            seen.display()
        ),
    )
    .expect("write");
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    let error = LocalCapturer::new(&stand_in)
        .capture(&world.spec(CaptureLimits::default()))
        .await
        .expect_err("the stand-in fails");

    assert!(
        matches!(error, CaptureError::Failed { code: Some(3), .. }),
        "{error}"
    );
    let env = std::fs::read_to_string(&seen).expect("the stand-in ran");
    // The test process has CARGO_* and NEXTEST_* variables; none of them gets through.
    let allowed = [
        "PATH",
        "HOME",
        "LANG",
        "LC_ALL",
        "TMPDIR",
        "PWD",
        "SHLVL",
        "_",
        "OLDPWD",
        // Set by the coverage run: a path for the profile of an instrumented build.
        "LLVM_PROFILE_FILE",
    ];
    for line in env.lines() {
        let name = line.split('=').next().unwrap_or_default();
        assert!(
            allowed.contains(&name),
            "{line} reached the capture:\n{env}"
        );
    }
}

#[cfg(target_os = "linux")]
mod podman {
    //! The Podman capturer, on CI (Podman; the image is pulled by its digest).

    use std::os::unix::fs::PermissionsExt;
    use std::time::Instant;

    use serde_json::Value;

    use super::*;
    use loom_run::capture::PodmanCapturer;

    /// `buildpack-deps:trixie-scm` (Debian with git), pinned by the digest of its multi-arch
    /// index (R-ad, decision 0014).
    const IMAGE: &str = "docker.io/library/buildpack-deps:trixie-scm@sha256:89616a31658cb4824ce7265ae639c9240d91662ac28a88538e644b5ae277e02f";
    /// P03's test image, for a stand-in worker container.
    const TEST_IMAGE: &str = "docker.io/library/debian:trixie-slim@sha256:8aa5a7bf5a1955bddbe7d74fcdd0b91ab30e74362a8b73af672b0481b35b44a0";
    /// Where this build's `loom` is mounted; the image's `loom` is a wrapper that runs it.
    const REAL_LOOM: &str = "/usr/local/bin/loom-build";

    fn podman(args: &[&str]) -> Result<String, String> {
        let out = Command::new("podman")
            .args(args)
            .output()
            .map_err(|e| format!("podman does not run: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
        }
    }

    /// Every container of `run`, running or not.
    fn containers(run: RunId) -> Vec<String> {
        listed(run).expect("podman ps runs")
    }

    fn listed(run: RunId) -> Result<Vec<String>, String> {
        let filter = format!("label=loom.run={run}");
        let out = podman(&["ps", "-a", "-q", "--filter", &filter])?;
        Ok(out.lines().map(str::to_owned).collect())
    }

    /// Removes every container of its run when dropped.
    struct Leftovers(RunId);

    impl Drop for Leftovers {
        fn drop(&mut self) {
            // Never panics: it may run while a failed test unwinds.
            for id in listed(self.0).unwrap_or_default() {
                let _ = podman(&["rm", "--force", "--time", "0", &id]);
            }
        }
    }

    /// A capturer whose `loom` first runs `before` (a shell line), then this build's `loom`.
    fn capturer(world: &World, before: &str) -> PodmanCapturer {
        podman(&["pull", "--quiet", IMAGE]).expect("pull the capture image");
        let wrapper = world.tmp.path().join("loom-wrapper");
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

    /// `podman inspect` of the run's capture container, once it runs.
    fn inspect_when_running(run: RunId) -> Value {
        let name = format!("loom-capture-{run}");
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Ok(text) = podman(&["inspect", &name]) {
                let all: Value = serde_json::from_str(&text).expect("inspect is JSON");
                return all[0].clone();
            }
            assert!(Instant::now() < deadline, "the capture container never ran");
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn strings(value: &Value) -> Vec<String> {
        value
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    // AC: TU-05.1
    #[tokio::test(flavor = "multi_thread")]
    async fn the_capture_container_is_locked_down_and_removed() {
        let world = World::new().await;
        let _guard = Leftovers(world.run);
        let capturer = capturer(&world, "sleep 3");
        let spec = world.spec(CaptureLimits::default());
        let run = world.run;

        let (capture, inspect) = tokio::join!(
            capturer.capture(&spec),
            tokio::task::spawn_blocking(move || inspect_when_running(run)),
        );
        let capture = capture.expect("the capture");
        let inspect = inspect.expect("inspect");
        let text = serde_json::to_string_pretty(&inspect).expect("json");

        assert_eq!(capture.manifest.head, world.head, "{text}");
        let host = &inspect["HostConfig"];
        assert_eq!(host["NetworkMode"], "none", "{text}");
        assert_eq!(host["ReadonlyRootfs"], true, "{text}");
        assert!(host["PidsLimit"].as_i64().unwrap_or(0) > 0, "{text}");
        assert!(host["Memory"].as_i64().unwrap_or(0) > 0, "{text}");
        assert!(strings(&host["CapAdd"]).is_empty(), "{text}");
        assert!(strings(&inspect["EffectiveCaps"]).is_empty(), "{text}");
        assert!(
            strings(&host["SecurityOpt"])
                .iter()
                .any(|o| o.starts_with("no-new-privileges")),
            "{text}"
        );
        let ulimits: Vec<String> = host["Ulimits"]
            .as_array()
            .expect("ulimits")
            .iter()
            .filter_map(|u| u["Name"].as_str().map(str::to_owned))
            .collect();
        for limit in ["RLIMIT_NOFILE", "RLIMIT_FSIZE"] {
            assert!(ulimits.iter().any(|u| u == limit), "{limit}: {text}");
        }
        // No environment of the host: only the image's own variables and the few Podman sets
        // itself; no credential, no proxy.
        let image_env: Value = serde_json::from_str(
            &podman(&[
                "image",
                "inspect",
                "--format",
                "{{json .Config.Env}}",
                IMAGE,
            ])
            .expect("image inspect"),
        )
        .expect("the image's env is JSON");
        let own: Vec<String> = strings(&image_env)
            .iter()
            .chain(
                ["container=", "HOME=", "HOSTNAME=", "TERM="]
                    .map(str::to_owned)
                    .iter(),
            )
            .filter_map(|var| var.split('=').next().map(str::to_owned))
            .collect();
        for var in strings(&inspect["Config"]["Env"]) {
            let name = var.split('=').next().unwrap_or_default();
            assert!(
                own.iter().any(|o| o == name),
                "{var} is from the host: {text}"
            );
        }
        // A capped log, and Podman's own kill past Loom's timeout (120 s + 10 s).
        assert_eq!(host["LogConfig"]["Type"], "k8s-file", "{text}");
        assert!(
            !matches!(
                host["LogConfig"]["Size"].as_str(),
                None | Some("" | "0B" | "-1B")
            ),
            "{text}"
        );
        assert_eq!(inspect["Config"]["Timeout"], 130, "{text}");
        // The clone at /work and the capture folder at /out, both per-run and locked; besides
        // them only this build's `loom` and its wrapper, read-only (CI, R-ad).
        let mounts = inspect["Mounts"].as_array().expect("mounts");
        let mut seen: Vec<&str> = mounts
            .iter()
            .filter_map(|m| m["Destination"].as_str())
            .collect();
        seen.sort_unstable();
        assert_eq!(
            seen,
            ["/out", "/usr/local/bin/loom", REAL_LOOM, "/work"],
            "{text}"
        );
        for mount in mounts {
            let options = strings(&mount["Options"]);
            if matches!(mount["Destination"].as_str(), Some("/work" | "/out")) {
                for option in ["nosuid", "nodev", "noexec"] {
                    assert!(options.iter().any(|o| o == option), "{option}: {text}");
                }
                assert_eq!(mount["RW"], true, "{text}");
            } else {
                assert_eq!(mount["RW"], false, "{text}");
            }
        }
        assert_eq!(
            inspect["Config"]["Labels"]["loom.run"],
            world.run.to_string(),
            "{text}"
        );
        assert!(containers(world.run).is_empty(), "the container is removed");
    }

    // AC: TU-05.4
    #[tokio::test(flavor = "multi_thread")]
    async fn a_capture_past_its_timeout_is_killed_and_removed() {
        let world = World::new().await;
        let _guard = Leftovers(world.run);
        let capturer = capturer(&world, "sleep 600");
        let started = Instant::now();

        let error = capturer
            .capture(&world.spec(short(Duration::from_secs(5))))
            .await
            .expect_err("a timeout");

        assert!(matches!(error, CaptureError::Timeout(_)), "{error}");
        assert!(started.elapsed() < Duration::from_secs(30));
        assert!(containers(world.run).is_empty(), "the container is removed");
    }

    // AC: TU-05.4
    #[tokio::test(flavor = "multi_thread")]
    async fn no_capture_starts_while_the_worker_still_runs() {
        let world = World::new().await;
        let _guard = Leftovers(world.run);
        podman(&["pull", "--quiet", TEST_IMAGE]).expect("pull the test image");
        let label = format!("loom.run={}", world.run);
        podman(&[
            "run", "-d", "--rm", "--label", &label, TEST_IMAGE, "sleep", "120",
        ])
        .expect("a stand-in worker");

        let error = capturer(&world, "")
            .capture(&world.spec(CaptureLimits::default()))
            .await
            .expect_err("refused");

        assert!(matches!(error, CaptureError::WorkerRunning(_)), "{error}");
        assert!(!world.out().exists(), "nothing was captured");
    }
}
