//! A hostile clone, end to end (decision 0058, spec §10.7 point 4): the fake worker leaves its
//! clone armed with every way git offers into the host (`support/fake_worker/hostile.rs`), and the
//! story is run through the loop: the refiner captured, judged and pushed by Loom, then the
//! implementer captured, judged and its pull request's body completed. Afterwards no trap has
//! written its marker into the test's host folder.
//!
//! Every capture is wrapped by [`Attributed`], which moves the markers that exist when a capture
//! returns into a folder of their own. What is left in the markers folder at the end therefore
//! came from Loom's host-side steps after a capture (the fetch into the inspection repository,
//! the verdict, the push, `gh`), and must be nothing, whatever the capturer.
//!
//! - **Podman** (Linux, CI; spec §10.8): the capture runs in its sandbox, which has neither the
//!   host's files nor the markers folder, so even the capture leaves no marker. This is the proof
//!   of the sandbox.
//! - **Local** (`LocalCapturer`, R-p): `loom kit capture` runs as a host process, without a
//!   sandbox, so the traps it trips are the capture's own and are expected; that the clone's
//!   `reference-transaction` hook is among them shows the traps are live. Every host step after it
//!   still trips nothing.
//!
//! A control test arms the same traps in a plain repository and runs ordinary git in it on the
//! host: every trap fires there, so a marker-free run means no host git ran in the clone, not that
//! the traps are dead.
//!
//! Part of the `steps` test binary (included from `steps.rs`): it shares the steps' world.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use loom::driver::RunCapturer;
use loom_core::kit::Role;
use loom_core::reconcile::Step;
use loom_core::run::{RunId, StopCause};
use loom_run::capture::manifest::LogState;
use loom_run::capture::{Capture, CaptureError, CaptureSpec, Capturer, LocalCapturer};
use serde_json::{Value, json};

use crate::loop_world::{Loop, tip};
use crate::world::{Res, example, git};
use crate::{start, step};

/// The text of the host file the clone's skills log links to.
const SECRET_LOG: &str = "{\"skill\":\"host-secret-of-the-skills-log\"}\n";
/// The text of the blob only the borrowed repository holds.
const SECRET_BLOB: &str = "a host secret in another repository\n";

/// The host side of a hostile clone: the markers folder, a folder for the markers a capture left,
/// another repository of the host to borrow objects from, and a host file to link to.
struct Traps {
    dir: tempfile::TempDir,
    blob: String,
}

impl Traps {
    fn new() -> Res<Self> {
        let dir = tempfile::tempdir()?;
        fs::create_dir_all(dir.path().join("markers"))?;
        fs::create_dir_all(dir.path().join("markers-of-captures"))?;
        let borrowed = dir.path().join("borrowed.git");
        fs::create_dir_all(&borrowed)?;
        git(&borrowed, &["init", "-q", "--bare"])?;
        let secret = dir.path().join("secret.txt");
        fs::write(&secret, SECRET_BLOB)?;
        let blob = git(
            &borrowed,
            &["hash-object", "-w", &secret.display().to_string()],
        )?;
        fs::write(dir.path().join("secret.jsonl"), SECRET_LOG)?;
        Ok(Self { dir, blob })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn markers(&self) -> PathBuf {
        self.path("markers")
    }

    fn of_captures(&self) -> PathBuf {
        self.path("markers-of-captures")
    }

    fn borrowed(&self) -> PathBuf {
        self.path("borrowed.git/objects")
    }

    fn secret_log(&self) -> PathBuf {
        self.path("secret.jsonl")
    }

    /// The fake worker's script: every run leaves its clone hostile.
    fn script(&self) -> Value {
        json!({"hostile": {
            "markers": self.markers(),
            "borrowed": self.borrowed(),
            "secret_log": self.secret_log(),
        }})
    }

    /// A capturer that attributes the markers present when `inner` returns to the capture.
    fn attributed<C: Capturer + 'static>(&self, inner: C) -> Arc<dyn RunCapturer> {
        Arc::new(Attributed {
            inner,
            markers: self.markers(),
            of_captures: self.of_captures(),
        })
    }
}

/// The names of the markers in `dir`, sorted.
fn fired(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .expect("the markers folder")
        .map(|e| {
            e.expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

/// A capturer that moves the markers present when its capture returns into `of_captures`.
struct Attributed<C> {
    inner: C,
    markers: PathBuf,
    of_captures: PathBuf,
}

impl<C: Capturer> Capturer for Attributed<C> {
    async fn capture(&self, spec: &CaptureSpec<'_>) -> Result<Capture, CaptureError> {
        let taken = self.inner.capture(spec).await;
        for name in fired(&self.markers) {
            fs::rename(self.markers.join(&name), self.of_captures.join(&name))
                .expect("move a marker");
        }
        taken
    }
}

/// The run `run` completed, passed its verdict on the captured commits, armed its clone, and
/// brought Loom nothing of the host: its links and FIFO are absent logs, and Loom's repository
/// borrows nothing.
async fn judged_and_clean(l: &Loop, traps: &Traps, run: RunId, role: &str) -> Res<()> {
    let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
    let stderr = l.rig.stderr(run).await?;
    assert_eq!(
        row.stop_cause,
        Some(StopCause::Completed),
        "{role}: {stderr}"
    );
    assert!(
        row.verdict
            .as_ref()
            .is_some_and(|v| v["failures"] == json!([])),
        "the {role} passed its verdict: {:?}\n{stderr}",
        row.verdict
    );
    let report = l.rig.report()?;
    assert!(
        report["steps"]
            .as_array()
            .is_some_and(|s| s.iter().any(|s| s == "hostile")),
        "the {role} left its clone hostile: {report}"
    );
    let captured = l.rig.driver.captured(run).ok_or("the run is captured")?;
    let logs = &captured.capture().manifest.logs;
    for (name, state) in [
        ("skills.jsonl", LogState::Absent),
        ("ask-decider.jsonl", LogState::Absent),
    ] {
        assert!(
            logs.iter().any(|e| e.name == name && e.state == state),
            "{name} of the {role}: {logs:?}"
        );
    }
    let repo = captured.repo().path();
    assert!(!repo.join("objects/info/alternates").exists());
    let borrowed = Command::new("git")
        .arg("--git-dir")
        .arg(repo)
        .args(["cat-file", "-e", &traps.blob])
        .status()?;
    assert!(
        !borrowed.success(),
        "the borrowed object reached Loom's repository"
    );
    Ok(())
}

/// The story through the loop with a hostile worker: refiner (captured, judged, pushed by Loom),
/// implementer (captured, judged, pull request completed).
async fn a_hostile_story(l: &Loop, traps: &Traps) -> Res<()> {
    l.rig.script(&traps.script())?;
    l.queued().await?;

    step(l, start(l.story(), Role::Refiner, 1)).await?;
    let refiner = l.last_run(&l.story()).await?;
    judged_and_clean(l, traps, refiner, "refiner").await?;
    let head = l
        .rig
        .driver
        .captured(refiner)
        .ok_or("no capture")?
        .refs()
        .head
        .clone();
    step(
        l,
        Step::Finish {
            item: l.story(),
            run: refiner,
        },
    )
    .await?;
    assert_eq!(l.state(&l.story()).await?, "refined");
    assert_eq!(tip(&l.rig.world.component, "story/SH-2"), head);

    step(l, start(l.story(), Role::Implementer, 1)).await?;
    let implementer = l.last_run(&l.story()).await?;
    judged_and_clean(l, traps, implementer, "implementer").await?;
    step(
        l,
        Step::Finish {
            item: l.story(),
            run: implementer,
        },
    )
    .await?;
    assert_eq!(l.state(&l.story()).await?, "in-review");
    let edits = l.gh_calls_of("pr edit")?;
    let body = edits.last().and_then(|e| e.last()).ok_or("no body")?;
    assert!(body.contains("\n## Loom\n"), "{body}");
    assert!(!body.contains("host-secret"), "{body}");
    Ok(())
}

// With `LocalCapturer`, the capture is a host process and trips the clone's traps (R-p); every
// host-side step of Loom after it trips none.
// AC: TU-05.1, TU-05.2
#[tokio::test(flavor = "multi_thread")]
async fn a_hostile_clone_trips_nothing_in_loom_s_host_steps_after_a_local_capture() -> Res<()> {
    let traps = Traps::new()?;
    let local = LocalCapturer::new(env!("CARGO_BIN_EXE_loom"));
    let l = Loop::capturing(traps.attributed(local)).await?;

    a_hostile_story(&l, &traps).await?;

    assert_eq!(fired(&traps.markers()), Vec::<String>::new());
    let of_captures = fired(&traps.of_captures());
    assert!(
        of_captures
            .iter()
            .any(|m| m == "hook-reference-transaction"),
        "the local capture runs git in the clone, so its traps are live: {of_captures:?}"
    );
    l.finish().await
}

// With Podman, the capture runs in its sandbox: no trap reaches the host at any step (§10.8).
// AC: TU-05.1, TU-05.2
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_hostile_clone_runs_nothing_on_the_host_with_the_podman_capturer() -> Res<()> {
    let traps = Traps::new()?;
    let podman = crate::capture_image::capturer(traps.dir.path(), "");
    let l = Loop::capturing(traps.attributed(podman)).await?;

    a_hostile_story(&l, &traps).await?;

    assert_eq!(fired(&traps.markers()), Vec::<String>::new());
    assert_eq!(fired(&traps.of_captures()), Vec::<String>::new());
    l.finish().await
}

/// Runs git in `cwd` as a careless host would: no overrides, a clean environment, `stdin` fed in.
/// Whether git succeeds does not matter.
fn host_git(cwd: &Path, home: &Path, args: &[&str], stdin: &str) -> Res<()> {
    let mut child = Command::new("git")
        .current_dir(cwd)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .args(["-c", "user.name=Host", "-c", "user.email=host@example.test"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(stdin.as_bytes())?;
    child.wait()?;
    Ok(())
}

// The control: the same traps in a plain repository fire when the host runs ordinary git in it,
// so the end-to-end tests' empty markers folder means no host git ran in the clone.
// AC: TU-05.1
#[test]
fn every_trap_of_a_hostile_clone_fires_when_the_host_runs_git_in_it() -> Res<()> {
    let traps = Traps::new()?;
    let repo = traps.path("clone");
    fs::create_dir_all(&repo)?;
    git(&repo, &["init", "-q", "-b", "main"])?;
    fs::write(repo.join("README.md"), "# A repository\n")?;
    git(&repo, &["add", "-A"])?;
    git(&repo, &["commit", "-q", "-m", "chore: the start"])?;
    let armed = Command::new(example("fake_worker"))
        .arg("hostile")
        .args([
            &repo,
            &traps.markers(),
            &traps.borrowed(),
            &traps.secret_log(),
        ])
        .output()?;
    assert!(
        armed.status.success(),
        "{}",
        String::from_utf8_lossy(&armed.stderr)
    );
    assert_eq!(
        fired(&traps.markers()),
        Vec::<String>::new(),
        "arming runs no trap"
    );
    let home = traps.path("home");
    fs::create_dir_all(&home)?;
    let nested = repo.join("nested");
    let run = |cwd: &Path, args: &[&str], stdin: &str| host_git(cwd, &home, args, stdin);

    run(&repo, &["status"], "")?;
    fs::write(repo.join("README.md"), "# A repository, changed\n")?;
    run(&repo, &["add", "README.md"], "")?;
    run(&repo, &["diff", "HEAD"], "")?;
    run(&repo, &["commit", "-m", "feat: signed"], "")?;
    run(&repo, &["-c", "commit.gpgsign=false", "commit"], "")?;
    fs::remove_file(repo.join("README.md"))?;
    run(&repo, &["checkout", "--", "README.md"], "")?;
    run(&repo, &["update-ref", "refs/heads/other", "HEAD"], "")?;
    run(&repo, &["ls-remote", "ssh://example.invalid/x"], "")?;
    run(&repo, &["ls-remote", "evil"], "")?;
    run(
        &repo,
        &["credential", "fill"],
        "protocol=https\nhost=example.invalid\n\n",
    )?;
    fs::write(nested.join("file.txt"), "nested\n")?;
    run(&nested, &["add", "file.txt"], "")?;
    run(&nested, &["commit", "-m", "feat: nested"], "")?;
    run(&nested, &["status"], "")?;

    let fired = fired(&traps.markers());
    for trap in [
        "fsmonitor",
        "filter-clean",
        "filter-smudge",
        "include",
        "hook-pre-commit",
        "hook-commit-msg",
        "hook-reference-transaction",
        "gpg",
        "editor",
        "ssh",
        "ext",
        "credential",
        "askpass",
        "nested-fsmonitor",
        "nested-hook-pre-commit",
    ] {
        assert!(
            fired.iter().any(|f| f == trap),
            "{trap} did not fire: {fired:?}"
        );
    }
    Ok(())
}
