//! The world of a driver test: a component repo and a planning repo (bare remotes made from the
//! fixture), a kit, a throwaway PostgreSQL, the fake `claude` and the fake `gh`, and a driver on
//! the local launcher with the stand-in decider.
//!
//! A binary includes this file with `#[path = "driver/world.rs"] mod world;` (and `mod support;`)
//! and uses all of it, so that no part of it is dead code in a binary (see `common/mod.rs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use loom::backoff::Backoff;
use loom::config::CaptureConfig;
use loom::driver::{
    Captured, Capturing, Driver, DriverError, Placement, RunCapturer, RunPlan, Settings,
};
use loom::github::Gh;
use loom::step::Remote;
use loom::verdict::Report;
use loom_core::kit::{Brief, Role};
use loom_core::run::{RawStreamStore, RunId, StopCause, StreamKind};
use loom_core::state::{ItemKind, ItemRef};
use loom_run::caps::Caps;
use loom_run::capture::{
    Capture, CaptureError, CaptureLimits, CaptureSpec, Capturer, LocalCapturer,
};
use loom_run::config::{KitRef, RunConfig};
use loom_run::launcher::{
    self, Exec, LaunchContext, LaunchError, Launcher, LocalLauncher, Session,
};
use loom_store::runs::{RunRow, RunStore};
use loom_store::testing::TestDb;
use loom_store::{PgRawStreamStore, StoreError};
use serde_json::{Value, json};

use crate::support::stand_in::StandIn;

pub type TestError = Box<dyn std::error::Error>;
pub type Res<T> = Result<T, TestError>;

/// The branch of the remotes.
pub const MAIN: &str = "main";
/// The story of the fixture the tests run.
pub const STORY: &str = "SH-2";
/// The version of the kit without runtime scripts.
pub const BARE_KIT: &str = "bare";
/// The epic of the fixture the slicer slices.
pub const EPIC: &str = "SH-1";
const TOKEN_VAR: &str = "LOOM_TEST_GH_TOKEN_B12A";

/// Runs `git <args>` in `cwd` with an identity of its own and returns trimmed stdout.
pub fn git(cwd: &Path, args: &[&str]) -> Res<String> {
    let out = Command::new("git")
        .current_dir(cwd)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.test"])
        .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(format!(
            "git {args:?} in {} failed: {}",
            cwd.display(),
            String::from_utf8_lossy(&out.stderr)
        )
        .into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// A built example of this package (`fake_worker`, `fake_gh`).
pub fn example(name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("the test binary's path");
    let profile = exe
        .parent()
        .and_then(Path::parent)
        .expect("the test binary lives in <target>/<profile>/deps");
    let path = profile
        .join("examples")
        .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.is_file(),
        "{name} is not built at {}; build it with `cargo build -p loom --examples`",
        path.display()
    );
    path
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// A bare remote whose `main` holds a commit of `seed`'s files; returns the remote.
fn remote_of(tmp: &Path, name: &str, seed: &Path) -> Res<PathBuf> {
    git(seed, &["init", "-q", "-b", MAIN])?;
    git(seed, &["add", "-A"])?;
    git(seed, &["commit", "-q", "-m", "chore: the seed"])?;
    let remote = tmp.join(format!("{name}.git"));
    fs::create_dir_all(&remote)?;
    git(&remote, &["init", "-q", "--bare", "-b", MAIN])?;
    git(
        seed,
        &[
            "push",
            "-q",
            &remote.display().to_string(),
            &format!("HEAD:{MAIN}"),
        ],
    )?;
    Ok(remote)
}

/// The files of a test: remotes, kit, data directory and the fake `gh`'s files.
pub struct World {
    pub tmp: tempfile::TempDir,
    /// The component's bare remote.
    pub component: PathBuf,
    /// The planning repo's bare remote.
    pub planning_remote: PathBuf,
    /// Loom's read-only copy of the planning repo (a plain folder).
    pub planning: PathBuf,
    /// The kit's repository.
    pub kit: PathBuf,
    /// Loom's data directory.
    pub data: PathBuf,
}

impl World {
    pub fn new() -> Res<Self> {
        let tmp = tempfile::tempdir()?;
        let base = tmp.path();
        let seed = base.join("seed");
        fs::create_dir_all(&seed)?;
        fs::write(seed.join("README.md"), "# The sandbox\n")?;
        let component = remote_of(base, "component", &seed)?;

        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/planning");
        let planning = base.join("planning");
        copy_dir(&fixture, &planning)?;
        let plan_seed = base.join("plan-seed");
        copy_dir(&fixture, &plan_seed)?;
        let planning_remote = remote_of(base, "planning", &plan_seed)?;

        let kit = base.join("kit");
        fs::create_dir_all(kit.join(".claude-plugin"))?;
        fs::write(
            kit.join(".claude-plugin/plugin.json"),
            r#"{"name":"loom-kit","version":"1.0.0"}"#,
        )?;
        let scripts = kit.join("skills/core-tools/bmad/scripts");
        fs::create_dir_all(&scripts)?;
        for name in loom_run::provision::SHARED_SCRIPTS {
            fs::write(scripts.join(name), "# a script\n")?;
        }
        git(&kit, &["init", "-q", "-b", MAIN])?;
        git(&kit, &["add", "-A"])?;
        git(&kit, &["commit", "-q", "-m", "chore: the kit"])?;
        // A version of the kit that has no runtime scripts to provision.
        git(&kit, &["checkout", "-q", "-b", BARE_KIT])?;
        git(&kit, &["rm", "-q", "-r", "skills"])?;
        git(&kit, &["commit", "-q", "-m", "chore: no scripts"])?;
        git(&kit, &["checkout", "-q", MAIN])?;
        Ok(Self {
            component,
            planning_remote,
            planning,
            kit,
            data: base.join("data"),
            tmp,
        })
    }

    /// A file of the test's own, such as the fake's script or report.
    pub fn file(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }

    /// A story run of `role` on the story of the fixture, after `earlier` runs.
    pub fn plan(&self, role: Role, attempt: u8, earlier: Vec<RunId>) -> RunPlan {
        RunPlan {
            item: ItemRef {
                project: "shop".into(),
                kind: ItemKind::Story,
                key: STORY.into(),
                component: "web".into(),
                epic: Some(EPIC.into()),
            },
            role,
            attempt,
            earlier_runs: earlier,
            planning: loom::poll::PlanningClone::at(self.planning.clone()),
            repo_url: self.component.display().to_string(),
            repo_slug: "shop/web".into(),
            branch: format!("story/{STORY}"),
            default_branch: MAIN.into(),
            kit: self.kit_ref(),
            kit_slug: "shop/kit".into(),
            caps: Caps::default(),
            model: None,
        }
    }

    /// A slicer run on the epic of the fixture, in a clone of the planning repo.
    pub fn slicing_plan(&self) -> RunPlan {
        RunPlan {
            item: ItemRef {
                project: "shop".into(),
                kind: ItemKind::Epic,
                key: EPIC.into(),
                component: "web".into(),
                epic: None,
            },
            role: Role::Slicer,
            attempt: 1,
            earlier_runs: Vec::new(),
            planning: loom::poll::PlanningClone::at(self.planning.clone()),
            repo_url: self.planning_remote.display().to_string(),
            repo_slug: "shop/planning".into(),
            branch: format!("loom/slice-{EPIC}"),
            default_branch: MAIN.into(),
            kit: self.kit_ref(),
            kit_slug: "shop/kit".into(),
            caps: Caps::default(),
            model: None,
        }
    }

    /// The pinned kit of the runs.
    pub fn kit_ref(&self) -> KitRef {
        KitRef {
            repository: self.kit.display().to_string(),
            version: MAIN.into(),
        }
    }
}

/// The capturer of this build's `loom`, on a host that cannot capture for its first tries: Loom's
/// failure, never the worker's. Each of those tries makes the capture folder before it fails, as a
/// capture that is cut off does.
pub struct Broken {
    inner: LocalCapturer,
    left: AtomicUsize,
}

impl Broken {
    /// Broken for the first `tries` captures.
    pub fn for_tries(tries: usize) -> Self {
        Self {
            inner: local_capturer(),
            left: AtomicUsize::new(tries),
        }
    }
}

impl Capturer for Broken {
    async fn capture(&self, spec: &CaptureSpec<'_>) -> Result<Capture, CaptureError> {
        let one_less = |left: usize| left.checked_sub(1);
        let order = Ordering::SeqCst;
        if self.left.try_update(order, order, one_less).is_err() {
            return Capturer::capture(&self.inner, spec).await;
        }
        fs::create_dir_all(&spec.out).expect("the capture folder");
        fs::write(spec.out.join("run.bundle"), "half of a bundle").expect("a file");
        Err(CaptureError::NotRootless)
    }
}

/// `loom kit capture` of this build, as a process.
pub fn local_capturer() -> LocalCapturer {
    LocalCapturer::new(env!("CARGO_BIN_EXE_loom"))
}

/// The launcher of a rig: the local one, whose sessions say that they could not be stopped, or removed
/// later, while the file `stays` exists, as a container that Podman cannot kill does.
#[derive(Clone)]
pub struct RigLauncher {
    inner: LocalLauncher,
    stays: PathBuf,
}

impl Launcher for RigLauncher {
    async fn start(&self, ctx: LaunchContext) -> Result<Box<dyn Session>, LaunchError> {
        let inner = self.inner.start(ctx).await?;
        Ok(Box::new(RigSession {
            inner,
            stays: self.stays.clone(),
        }))
    }

    async fn abort(&self, run: RunId) -> Result<(), LaunchError> {
        if self.stays.exists() {
            return Err(LaunchError::Other("it does not go away".to_owned()));
        }
        self.inner.abort(run).await
    }
}

struct RigSession {
    inner: Box<dyn Session>,
    stays: PathBuf,
}

impl Session for RigSession {
    fn exec<'a>(
        &'a mut self,
        args: &'a [String],
        stdin: Option<String>,
    ) -> launcher::BoxFuture<'a, Result<Exec, LaunchError>> {
        self.inner.exec(args, stdin)
    }

    fn stop(&mut self) -> launcher::BoxFuture<'_, Result<(), LaunchError>> {
        Box::pin(async move {
            self.inner.stop().await?;
            if self.stays.exists() {
                return Err(LaunchError::Other("it does not stop".to_owned()));
            }
            Ok(())
        })
    }

    fn image_id(&self) -> Option<String> {
        self.inner.image_id()
    }

    fn kit_dir(&self) -> String {
        self.inner.kit_dir()
    }
}

/// What a run came to once it is settled, as its record says.
#[derive(Debug)]
pub struct Ran {
    pub run: RunId,
    pub cause: StopCause,
    pub report: Option<Report>,
    pub escalated: bool,
    pub head: Option<String>,
    pub brief: Brief,
}

impl Ran {
    /// Whether the run completed and its verdict found nothing undone.
    pub fn passed(&self) -> bool {
        self.report.as_ref().is_some_and(Report::passed)
    }
}

/// The driver the tests run.
pub type RigDriver = Driver<RigLauncher, PgRawStreamStore>;

/// A driver on a throwaway database, with the files the fakes share.
pub struct Rig {
    pub world: World,
    pub db: TestDb,
    pub runs: RunStore,
    pub driver: Arc<RigDriver>,
    config: RunConfig,
}

impl Rig {
    pub async fn new() -> Res<Self> {
        Self::with(|config| config, |gh| gh, Arc::new(StandIn::default())).await
    }

    /// A rig whose config, `gh` client and decider the test changes.
    pub async fn with(
        config: impl FnOnce(RunConfig) -> RunConfig,
        gh: impl FnOnce(Gh) -> Gh,
        decider: Arc<dyn loom_core::decider::Decider>,
    ) -> Res<Self> {
        let capturer = Arc::new(local_capturer());
        Self::capturing(config, gh, decider, capturer, CaptureLimits::default()).await
    }

    /// Like [`Rig::with`], with the capturer the test names instead of the local one, under the
    /// capture caps `limits`.
    pub async fn capturing(
        config: impl FnOnce(RunConfig) -> RunConfig,
        gh: impl FnOnce(Gh) -> Gh,
        decider: Arc<dyn loom_core::decider::Decider>,
        capturer: Arc<dyn RunCapturer>,
        limits: CaptureLimits,
    ) -> Res<Self> {
        let world = World::new()?;
        let db = TestDb::create().await?;
        let runs = RunStore::new(db.pool().clone());
        let run_config = config(RunConfig::from_toml(&format!(
            "data_dir = '{}'\nimage = 'i'\nproxy_image = 'p'\n",
            world.data.display()
        ))?);
        fs::write(world.file("script.json"), "{}")?;
        let driver = Self::driver_over(&world, &db, &run_config, gh, decider, capturer, limits);
        Ok(Self {
            world,
            db,
            runs,
            driver,
            config: run_config,
        })
    }

    /// A driver over `world` and `db`: what a server makes when it starts.
    fn driver_over(
        world: &World,
        db: &TestDb,
        config: &RunConfig,
        gh: impl FnOnce(Gh) -> Gh,
        decider: Arc<dyn loom_core::decider::Decider>,
        capturer: Arc<dyn RunCapturer>,
        limits: CaptureLimits,
    ) -> Arc<RigDriver> {
        let fake_gh = example("fake_gh");
        let state = world.file("gh-state.json");
        let launcher = LocalLauncher::new(example("fake_worker"))
            .with_env(
                "FAKE_CLAUDE_SCRIPT",
                world.file("script.json").display().to_string(),
            )
            .with_env(
                "FAKE_CLAUDE_REPORT",
                world.file("report.json").display().to_string(),
            )
            .with_env("FAKE_CLAUDE_GH", fake_gh.display().to_string())
            .with_env("FAKE_GH_STATE", state.display().to_string())
            .with_env(
                "FAKE_GH_LOG",
                world.file("gh-calls.jsonl").display().to_string(),
            );
        let launcher = RigLauncher {
            inner: launcher,
            stays: world.file("session-stays"),
        };
        let gh = gh(Gh::new(TOKEN_VAR)
            .with_program(fake_gh)
            .with_home(world.file("gh-home"))
            .with_env_source(|name| (name == TOKEN_VAR).then(|| "token".to_owned()))
            .with_env("FAKE_GH_STATE", state.display().to_string())
            .with_env(
                "FAKE_GH_LOG",
                world.file("gh-calls.jsonl").display().to_string(),
            ));
        Arc::new(
            Driver::new(
                config.clone(),
                launcher,
                PgRawStreamStore::new(db.pool().clone()),
                RunStore::new(db.pool().clone()),
                decider,
                Arc::new(gh),
                Capturing::new(
                    capturer,
                    CaptureConfig {
                        limits,
                        max_document_bytes: loom_run::check::DEFAULT_MAX_DOCUMENT_BYTES,
                        image: "i".to_owned(),
                    },
                    Remote::ambient(),
                )
                .with_backoff(Backoff::new([Duration::from_millis(10); 2])),
            )
            .with_settings(Settings {
                loom_program: env!("CARGO_BIN_EXE_loom").to_owned(),
                placement: Placement::Host,
                max_document_bytes: loom_run::check::DEFAULT_MAX_DOCUMENT_BYTES,
            }),
        )
    }

    /// Puts another driver in the place of this one, over the same data directory and database, which
    /// captures under `limits`: what a restart of Loom does. The old one's memory is gone.
    pub fn restart(&mut self, limits: CaptureLimits) {
        let capturer = Arc::new(local_capturer());
        let (world, db, decider) = (&self.world, &self.db, Arc::new(StandIn::default()));
        let config = &self.config;
        self.driver = Self::driver_over(world, db, config, |gh| gh, decider, capturer, limits);
    }

    /// Runs `plan` to its worker's end and settles the run, as the loop's next pass does.
    pub async fn run(&self, plan: RunPlan) -> Result<Ran, DriverError> {
        let run = self.driver.run(plan.clone()).await?.run;
        let gone = || StoreError::NoSuchRun { run };
        let row = self.runs.get(run).await?.ok_or_else(gone)?;
        if row.closed_at.is_none() {
            self.driver.settle(&row, &plan).await?;
        }
        let row = self.runs.get(run).await?.ok_or_else(gone)?;
        Ok(Ran {
            run,
            report: Report::stored(&row),
            cause: row.stop_cause.ok_or_else(gone)?,
            escalated: self.runs.escalated(run).await?,
            head: row.head_commit,
            brief: row.inputs.brief,
        })
    }

    /// The record of `run` and the plan it was made with.
    pub async fn recorded(&self, run: RunId) -> Res<(RunRow, RunPlan)> {
        let row = self.runs.get(run).await?.ok_or("the run has no record")?;
        let plan = match row.role {
            Role::Slicer => self.world.slicing_plan(),
            Role::Refiner | Role::Implementer => self.world.plan(row.role, row.attempt, vec![]),
        };
        Ok((row, plan))
    }

    /// The capture of `run`, opened again.
    pub async fn captured(&self, run: RunId) -> Res<Option<Captured>> {
        let (row, plan) = self.recorded(run).await?;
        Ok(self.driver.captured(&row, &plan).await?)
    }

    /// Loses the clone and the capture of `run`, as a disk does.
    pub fn lose(&self, run: RunId) {
        for what in ["runs", "captures"] {
            // One of the two is not there.
            let _ = fs::remove_dir_all(self.world.data.join(what).join(run.to_string()));
        }
    }

    /// Tells the fake `claude` what to do in the next run.
    pub fn script(&self, script: &Value) -> Res<()> {
        fs::write(self.world.file("script.json"), script.to_string())?;
        Ok(())
    }

    /// Makes the next `n` `gh pr view` fail, as GitHub does for a while.
    pub fn fail_views(&self, n: u32) -> Res<()> {
        fs::write(self.world.file("gh-state.json.fail-views"), n.to_string())?;
        Ok(())
    }

    /// What the last run of the fake `claude` was given and did.
    pub fn report(&self) -> Res<Value> {
        Ok(serde_json::from_str(&fs::read_to_string(
            self.world.file("report.json"),
        )?)?)
    }

    /// The calls the fake `gh` got, as their argument lists.
    pub fn gh_calls(&self) -> Res<Vec<Vec<String>>> {
        let text = fs::read_to_string(self.world.file("gh-calls.jsonl")).unwrap_or_default();
        text.lines()
            .map(|l| {
                Ok(serde_json::from_value(
                    serde_json::from_str::<Value>(l)?["argv"].clone(),
                )?)
            })
            .collect()
    }

    /// What the CLI of a run wrote to its standard error, for a failure message.
    pub async fn stderr(&self, run: RunId) -> Res<String> {
        let raw = PgRawStreamStore::new(self.db.pool().clone());
        Ok(String::from_utf8_lossy(&raw.read(run, StreamKind::Stderr).await?).into_owned())
    }

    /// Drops the throwaway database.
    pub async fn finish(self) -> Res<()> {
        self.db.drop_db().await?;
        Ok(())
    }
}

/// The script that makes a run fail.
pub fn failing() -> Value {
    json!({"fail": true})
}
