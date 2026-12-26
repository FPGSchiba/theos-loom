//! A hostile clone, end to end (decision 0058, spec §10.7 point 4): the fake worker leaves its
//! clone armed with every way git offers into the host (`support/fake_worker/hostile.rs`), and the
//! story is run through the loop: the refiner captured, judged and pushed by Loom, then the
//! implementer captured, judged and its pull request's body completed. Afterwards no trap has
//! written its marker into the test's host folder.
//!
//! Every marker is attributed to the step that wrote it:
//! - the markers folder is checked empty after each step of the loop (each run's start, which
//!   runs the worker, captures and judges; each finish, which pushes or completes the pull
//!   request), so a marker of a host step fails the test at that step;
//! - every capture is wrapped by [`Attributed`]: markers present when a capture *starts* (from the
//!   worker or an earlier host step) go into `markers-before-captures`, which must stay empty;
//!   markers present when it *returns* are the capture's own and go into `markers-of-captures`.
//!
//! What each variant proves:
//! - **Podman** (Linux, CI; spec §10.8): no marker anywhere, `markers-of-captures` included: the
//!   capture's sandbox has neither the host's files nor the markers folder, so nothing of the
//!   clone reaches the host, from the capture or from any host step. One trap needs nothing of the
//!   host and does run in the container, which it proves by a file in the capture's folder. This is
//!   the proof of the sandbox.
//! - **Local** (`LocalCapturer`, R-p): `loom kit capture` is a host process without a sandbox, so
//!   it trips traps (asserted, among them the clone's `reference-transaction` hook: the traps are
//!   live); no host step before or after a capture trips any. The sandbox itself is not proven
//!   here.
//!
//! A control test arms the same traps in a plain repository and runs ordinary git in it on the
//! host: every trap fires there, so a marker-free run means no host git ran in the clone, not that
//! the traps are dead.
//!
//! Part of the `steps` test binary (included from `steps.rs`): it shares the steps' world.

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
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

/// The `inside` line of the traps: a file in the capture's own folder, as only the capture's
/// container has it at `/out`.
const INSIDE: &str = "[ -w /out ] && touch /out/inside;";
/// The same, and a folder in it that nobody may enter.
const INSIDE_CLOSED: &str =
    "[ -w /out ] && touch /out/inside && mkdir -p /out/closed/inner && chmod 000 /out/closed;";

/// The host side of a hostile clone: the markers folder, a folder for the markers a capture left,
/// another repository of the host to borrow objects from, and a host file to link to.
struct Traps {
    dir: tempfile::TempDir,
    blob: String,
    inside: &'static str,
}

impl Traps {
    fn new() -> Res<Self> {
        Self::with_inside(INSIDE)
    }

    /// The traps whose line in the capture's sandbox is `inside`.
    fn with_inside(inside: &'static str) -> Res<Self> {
        let dir = tempfile::tempdir()?;
        fs::create_dir_all(dir.path().join("markers"))?;
        fs::create_dir_all(dir.path().join("markers-of-captures"))?;
        fs::create_dir_all(dir.path().join("markers-before-captures"))?;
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
        Ok(Self { dir, blob, inside })
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn markers(&self) -> PathBuf {
        self.path("markers")
    }

    fn before_captures(&self) -> PathBuf {
        self.path("markers-before-captures")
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
            "inside": self.inside,
        }})
    }

    /// A capturer that attributes markers around each capture of `inner` (see [`Attributed`]).
    fn attributed<C: Capturer + 'static>(&self, inner: C) -> Arc<dyn RunCapturer> {
        Arc::new(Attributed {
            inner,
            markers: self.markers(),
            before_captures: self.before_captures(),
            of_captures: self.of_captures(),
            ran_inside: self.path("ran-inside-captures"),
        })
    }

    /// In how many captures the worker's line ran inside the sandbox.
    fn ran_inside(&self) -> usize {
        fs::read_to_string(self.path("ran-inside-captures"))
            .unwrap_or_default()
            .len()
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

/// Moves every marker in `from` into `to`.
fn move_markers(from: &Path, to: &Path) {
    for name in fired(from) {
        fs::rename(from.join(&name), to.join(&name)).expect("move a marker");
    }
}

/// A capturer that moves the markers present when its capture starts into `before_captures` (they
/// are not the capture's; the tests assert that folder empty) and those present when it returns
/// into `of_captures` (the capture's own). Recorded rather than panicked on, so a marker can't be
/// lost in how the driver handles a panicking capture.
struct Attributed<C> {
    inner: C,
    markers: PathBuf,
    before_captures: PathBuf,
    of_captures: PathBuf,
    /// Gets one byte per capture whose folder holds what the worker's line made in the sandbox.
    ran_inside: PathBuf,
}

impl<C: Capturer> Capturer for Attributed<C> {
    async fn capture(&self, spec: &CaptureSpec<'_>) -> Result<Capture, CaptureError> {
        move_markers(&self.markers, &self.before_captures);
        let taken = self.inner.capture(spec).await;
        move_markers(&self.markers, &self.of_captures);
        if spec.out.join("inside").exists() {
            let before = fs::read_to_string(&self.ran_inside).unwrap_or_default();
            fs::write(&self.ran_inside, before + "x").expect("note the capture");
        }
        taken
    }
}

/// No marker is in the markers folder or was found before a capture, after `what`.
fn none_after(traps: &Traps, what: &str) {
    assert_eq!(
        fired(&traps.markers()),
        Vec::<String>::new(),
        "markers of host steps, after {what}"
    );
    assert_eq!(
        fired(&traps.before_captures()),
        Vec::<String>::new(),
        "markers present when a capture started, after {what}"
    );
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
    none_after(traps, "the refiner's run, capture and verdict");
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
    none_after(traps, "the refiner's finish (Loom's push)");
    assert_eq!(l.state(&l.story()).await?, "refined");
    assert_eq!(tip(&l.rig.world.component, "story/SH-2"), head);

    step(l, start(l.story(), Role::Implementer, 1)).await?;
    let implementer = l.last_run(&l.story()).await?;
    none_after(traps, "the implementer's run, capture and verdict");
    judged_and_clean(l, traps, implementer, "implementer").await?;
    step(
        l,
        Step::Finish {
            item: l.story(),
            run: implementer,
        },
    )
    .await?;
    none_after(traps, "the implementer's finish (the pull request's body)");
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

    assert_eq!(fired(&traps.of_captures()), Vec::<String>::new());
    // The sandbox was put to the test: the worker's own program did run in both captures.
    assert_eq!(traps.ran_inside(), 2);
    l.finish().await
}

// What the worker's program leaves in the capture's folder, a folder that nobody may enter, ends
// its own run and stops neither Loom nor its next start.
// AC: TU-05.4
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_that_closes_a_folder_in_the_capture_fails_its_run_and_no_restart() -> Res<()> {
    let traps = Traps::with_inside(INSIDE_CLOSED)?;
    let podman = crate::capture_image::capturer(traps.dir.path(), "");
    let l = Loop::capturing(traps.attributed(podman)).await?;
    l.rig.script(&traps.script())?;
    l.queued().await?;

    step(&l, start(l.story(), Role::Refiner, 1)).await?;

    let run = l.last_run(&l.story()).await?;
    let row = l.deps.stores.runs.get(run).await?.ok_or("no run")?;
    assert_eq!(traps.ran_inside(), 1);
    assert_eq!(row.stop_cause, Some(StopCause::Failed { exit_code: None }));
    let said = &row.verdict.ok_or("no verdict")?["failures"][0]["what"];
    assert!(
        said.as_str().is_some_and(|w| w.starts_with("capture: ")),
        "{said}"
    );
    // The next start's sweep, also over such a folder that a crash left.
    let data = &l.rig.world.data;
    let left = data.join("captures/left/closed");
    fs::create_dir_all(left.join("inner"))?;
    fs::set_permissions(&left, std::os::unix::fs::PermissionsExt::from_mode(0o000))?;
    loom::inspect::sweep_runs(data).await?;
    assert!(!data.join("captures").exists());
    l.finish().await
}

/// Runs git in `cwd` as a careless host would: no overrides, a clean environment, `stdin` fed in.
/// Returns whether it succeeded, and adds the call and its outcome to `log`.
fn host_git(cwd: &Path, home: &Path, args: &[&str], stdin: &str, log: &mut String) -> Res<bool> {
    let mut child = Command::new("git")
        .current_dir(cwd)
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home)
        .args(["-c", "user.name=Host", "-c", "user.email=host@example.test"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("no stdin")?
        .write_all(stdin.as_bytes())?;
    let out = child.wait_with_output()?;
    write!(
        log,
        "git {args:?} in {}: {}\n{}",
        cwd.display(),
        out.status,
        String::from_utf8_lossy(&out.stderr)
    )?;
    Ok(out.status.success())
}

/// A plain host's git, with a log of every call for the failure messages.
struct Host {
    home: PathBuf,
    log: String,
}

impl Host {
    /// Runs git, which must succeed.
    fn must(&mut self, cwd: &Path, args: &[&str]) -> Res<()> {
        let ok = host_git(cwd, &self.home, args, "", &mut self.log)?;
        assert!(ok, "git {args:?} failed:\n{}", self.log);
        Ok(())
    }

    /// Runs git, which may fail (its trap makes it fail, or it reaches for the network).
    fn may(&mut self, cwd: &Path, args: &[&str], stdin: &str) -> Res<()> {
        host_git(cwd, &self.home, args, stdin, &mut self.log).map(drop)
    }
}

/// Every trap the fake worker arms, by its marker's name.
const TRAPS: [&str; 28] = [
    "fsmonitor",
    "filter-clean",
    "filter-smudge",
    "include",
    "gpg",
    "editor",
    "ssh",
    "askpass",
    "credential",
    "ext",
    "hook-pre-commit",
    "hook-prepare-commit-msg",
    "hook-commit-msg",
    "hook-post-commit",
    "hook-reference-transaction",
    "hook-post-checkout",
    "hook-post-merge",
    "hook-pre-push",
    "hook-post-rewrite",
    "hook-post-index-change",
    "hook-pre-auto-gc",
    "hook-pre-rebase",
    "nested-fsmonitor",
    "nested-hook-pre-commit",
    "nested-hook-prepare-commit-msg",
    "nested-hook-commit-msg",
    "nested-hook-post-commit",
    "nested-hook-reference-transaction",
];

/// `git -c commit.gpgsign=false <args>`.
fn unsigned<'a>(args: &[&'a str]) -> Vec<&'a str> {
    let mut all = vec!["-c", "commit.gpgsign=false"];
    all.extend_from_slice(args);
    all
}

// The control: the same traps in a plain repository all fire when the host runs ordinary git in
// it, so the end-to-end tests' empty markers folders mean no host git ran in the clone, not that a
// trap is dead.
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
    let pushed = traps.path("pushed.git");
    fs::create_dir_all(&pushed)?;
    git(&pushed, &["init", "-q", "--bare"])?;
    let home = traps.path("home");
    fs::create_dir_all(&home)?;
    let mut host = Host {
        home,
        log: String::new(),
    };
    let nested = repo.join("nested");

    host.may(&repo, &["status"], "")?;
    fs::write(repo.join("README.md"), "# A repository, changed\n")?;
    host.must(&repo, &["add", "README.md"])?;
    host.may(&repo, &["diff", "HEAD"], "")?;
    // Signed: the hooks of a commit run, then the signing program, which fails it.
    host.may(&repo, &["commit", "-q", "-m", "feat: signed"], "")?;
    // No message: the editor runs and leaves it empty, which aborts the commit.
    host.may(&repo, &unsigned(&["commit", "-q"]), "")?;
    host.must(&repo, &unsigned(&["commit", "-q", "-m", "feat: one"]))?;
    host.must(&repo, &unsigned(&["commit", "-q", "--amend", "--no-edit"]))?;
    fs::remove_file(repo.join("README.md"))?;
    host.must(&repo, &["checkout", "-q", "--", "README.md"])?;
    host.must(&repo, &["checkout", "-q", "-b", "side"])?;
    fs::write(repo.join("side.txt"), "side\n")?;
    host.must(&repo, &["add", "side.txt"])?;
    host.must(&repo, &unsigned(&["commit", "-q", "-m", "feat: side"]))?;
    host.must(&repo, &["checkout", "-q", "main"])?;
    host.must(&repo, &unsigned(&["merge", "-q", "--no-edit", "side"]))?;
    host.must(&repo, &["checkout", "-q", "-b", "topic", "HEAD~1"])?;
    fs::write(repo.join("topic.txt"), "topic\n")?;
    host.must(&repo, &["add", "topic.txt"])?;
    host.must(&repo, &unsigned(&["commit", "-q", "-m", "feat: topic"]))?;
    host.must(&repo, &unsigned(&["rebase", "-q", "main"]))?;
    let target = pushed.display().to_string();
    host.must(&repo, &["push", "-q", &target, "HEAD:refs/heads/main"])?;
    // Two packs over a limit of one: `gc --auto` decides to collect and asks its hook first.
    host.must(&repo, &["repack", "-q"])?;
    fs::write(repo.join("more.txt"), "more\n")?;
    host.must(&repo, &["add", "more.txt"])?;
    host.must(&repo, &unsigned(&["commit", "-q", "-m", "feat: more"]))?;
    host.must(&repo, &["repack", "-q"])?;
    let gc = ["-c", "gc.autoPackLimit=1", "-c", "gc.autoDetach=false"];
    host.may(&repo, &[gc[0], gc[1], gc[2], gc[3], "gc", "--auto"], "")?;
    host.may(&repo, &["ls-remote", "ssh://example.invalid/x"], "")?;
    host.may(&repo, &["ls-remote", "evil"], "")?;
    host.may(
        &repo,
        &["credential", "fill"],
        "protocol=https\nhost=example.invalid\n\n",
    )?;
    fs::write(nested.join("file.txt"), "nested\n")?;
    host.must(&nested, &["add", "file.txt"])?;
    host.must(&nested, &["commit", "-q", "-m", "feat: nested"])?;
    host.may(&nested, &["status"], "")?;

    let fired = fired(&traps.markers());
    let dead: Vec<&str> = TRAPS
        .into_iter()
        .filter(|trap| !fired.iter().any(|f| f == trap))
        .collect();
    assert!(
        dead.is_empty(),
        "traps that did not fire: {dead:?}\nfired: {fired:?}\n{}",
        host.log
    );
    Ok(())
}
